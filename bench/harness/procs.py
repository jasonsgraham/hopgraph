"""Runs one command and measures it: wall time, CPU time, peak memory, and hardware counters.

Methods per OS (bench/harness.md, "Measurements"):

- Peak memory is the process tree's peak non-file-backed resident memory. macOS: the kernel's
  exact lifetime peak `phys_footprint` of the root process, read from the zombie before it is
  reaped, combined with sampled footprints of any descendants. Linux: sampled `RssAnon + RssShmem`
  from /proc/<pid>/status, summed over the tree.
  Windows: the job object's `PeakJobMemoryUsed`, the exact peak committed private memory of the
  whole tree (commit, so memory a process commits but never touches counts too).
- Counters are cycles and instructions. macOS: the kernel's per-task counters
  (`proc_pid_rusage` RUSAGE_INFO_V6, no root needed), exact for the root process. Linux:
  `perf stat`, which counts the whole tree. Windows: none (user mode has no per-process counters).
- CPU time: `wait4` on macOS and Linux; the job object's accounting on Windows. Both cover the
  whole tree.
"""

from __future__ import annotations

__lazy_modules__ = ["pathlib", "shutil", "signal", "subprocess", "tempfile"]

import ctypes
import functools
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import threading
import time
from dataclasses import dataclass, field
from pathlib import Path

MAC = sys.platform == "darwin"
LINUX = sys.platform.startswith("linux")
WINDOWS = sys.platform == "win32"


@dataclass
class Measurement:
    exit_code: int
    timed_out: bool
    wall_s: float
    user_s: float
    sys_s: float
    peak_rss_bytes: int | None
    peak_rss_method: str
    rss_samples: int
    max_processes: int
    cycles: int | None = None
    instructions: int | None = None
    counters: dict = field(default_factory=dict)  # source, complete, reason, and per-OS extras
    memory_limit_hit: bool = False

    def as_dict(self) -> dict:
        return {k: v for k, v in self.__dict__.items()}


# ---------------------------------------------------------------------------------------------
# macOS: libproc


class _RusageV6(ctypes.Structure):
    _fields_ = [("uuid", ctypes.c_uint8 * 16)] + [
        (name, ctypes.c_uint64)
        for name in (
            "user_time system_time pkg_idle_wkups interrupt_wkups pageins wired_size resident_size "
            "phys_footprint proc_start_abstime proc_exit_abstime child_user_time child_system_time "
            "child_pkg_idle_wkups child_interrupt_wkups child_pageins child_elapsed_abstime "
            "diskio_bytesread diskio_byteswritten qos_default qos_maintenance qos_background qos_utility "
            "qos_legacy qos_user_initiated qos_user_interactive billed_system_time serviced_system_time "
            "logical_writes lifetime_max_phys_footprint instructions cycles billed_energy serviced_energy "
            "interval_max_phys_footprint runnable_time flags user_ptime system_ptime pinstructions pcycles "
            "energy_nj penergy_nj secure_time_in_system secure_ptime_in_system neural_footprint "
            "lifetime_max_neural_footprint interval_max_neural_footprint"
        ).split()
    ] + [("reserved", ctypes.c_uint64 * 9)]


_RUSAGE_INFO_V6 = 6
_P_PID = 1  # macOS <sys/wait.h>
_WEXITED = 0x04
_WNOWAIT = 0x20


class _Libproc:
    def __init__(self) -> None:
        self.libc = ctypes.CDLL(None, use_errno=True)
        self.libc.proc_pid_rusage.argtypes = [ctypes.c_int, ctypes.c_int, ctypes.c_void_p]
        self.libc.proc_listchildpids.argtypes = [ctypes.c_int, ctypes.c_void_p, ctypes.c_int]
        self.libc.waitid.argtypes = [ctypes.c_int, ctypes.c_uint, ctypes.c_void_p, ctypes.c_int]
        self.children_buf = (ctypes.c_int * 4096)()

    def rusage(self, pid: int) -> _RusageV6 | None:
        info = _RusageV6()
        return None if self.libc.proc_pid_rusage(pid, _RUSAGE_INFO_V6, ctypes.byref(info)) else info

    def children(self, pid: int) -> list[int]:
        n = self.libc.proc_listchildpids(pid, self.children_buf, ctypes.sizeof(self.children_buf))
        return list(self.children_buf[:n]) if n > 0 else []

    def wait_exited_nowait(self, pid: int) -> None:
        """Blocks until pid exits, leaving it a zombie so its rusage can still be read."""
        siginfo = ctypes.create_string_buffer(128)
        while self.libc.waitid(_P_PID, pid, siginfo, _WEXITED | _WNOWAIT) != 0:
            if ctypes.get_errno() != 4:  # EINTR
                raise OSError(ctypes.get_errno(), "waitid")


_libproc: _Libproc | None = None
_libproc_lock = threading.Lock()


def _mac() -> _Libproc:
    global _libproc
    if _libproc is None:
        with _libproc_lock:
            if _libproc is None:
                _libproc = _Libproc()
    return _libproc


# ---------------------------------------------------------------------------------------------
# Linux: /proc and perf


def _linux_children(pid: int) -> list[int]:
    out: list[int] = []
    try:
        for tid in os.listdir(f"/proc/{pid}/task"):
            try:
                with open(f"/proc/{pid}/task/{tid}/children", encoding="ascii") as f:
                    out.extend(int(c) for c in f.read().split())
            except OSError:
                pass
    except OSError:
        pass
    return out


def _linux_status_kb(pid: int) -> tuple[int, int] | None:
    """(RssAnon + RssShmem, VmHWM) in kB, or None once the process is gone."""
    try:
        with open(f"/proc/{pid}/status", encoding="ascii", errors="replace") as f:
            text = f.read()
    except OSError:
        return None
    fields = {}
    for line in text.splitlines():
        key, _, rest = line.partition(":")
        if key in ("RssAnon", "RssShmem", "VmHWM"):
            fields[key] = int(rest.split()[0])
    if "RssAnon" not in fields:  # a zombie has no memory fields
        return None
    return fields["RssAnon"] + fields.get("RssShmem", 0), fields.get("VmHWM", 0)


@functools.cache
def perf_plan() -> tuple[list[str] | None, str]:
    """The perf events to count on this Linux machine, or None and the reason counters are off.

    perf refuses to run the workload at all when it can't count an event (a VM without a PMU),
    so it is probed once with `true` before any measured command is wrapped in it.
    """
    perf = shutil.which("perf")
    if perf is None:
        return None, "perf is not installed (linux-tools)"
    try:
        with open("/proc/sys/kernel/perf_event_paranoid", encoding="ascii") as f:
            paranoid = int(f.read())
    except OSError:
        return None, "perf_event_paranoid is unreadable"
    if paranoid <= 1:
        events, scope = "cycles,instructions", "user and kernel"
    elif paranoid == 2:
        events, scope = "cycles:u,instructions:u", "user only (perf_event_paranoid 2)"
    else:
        return None, f"perf_event_paranoid is {paranoid}; counters need <= 2 (bench/machines.md)"
    probe = subprocess.run(
        [perf, "stat", "-x", ",", "-e", events, "--", "true"],
        capture_output=True, encoding="utf-8", errors="replace", check=False,
    )
    totals, problem = parse_perf_csv(probe.stderr)
    if probe.returncode != 0 or problem or None in totals.values() or len(totals) < 2:
        first = next((ln for ln in probe.stderr.splitlines() if ln.strip()), "no output")
        return None, f"perf can't count here: {problem or first}"
    return [perf, events], scope


def parse_perf_csv(text: str) -> tuple[dict[str, int | None], str | None]:
    """perf stat -x, output -> {'cycles': n, 'instructions': n}. Hybrid CPUs report one line per
    core type (cpu_core/cycles/, cpu_atom/cycles/), which are summed."""
    totals: dict[str, int | None] = {}
    problems = []
    for line in text.splitlines():
        if not line or line.startswith("#"):
            continue
        parts = line.split(",")
        if len(parts) < 3:
            continue
        value, event = parts[0], parts[2]
        base = event.split("/")[-2] if event.count("/") >= 2 else event
        base = base.split(":")[0]
        if base not in ("cycles", "instructions"):
            continue
        if not value or value.startswith("<"):
            problems.append(f"{event} {value or '<empty>'}")
            totals.setdefault(base, None)
            continue
        totals[base] = (totals.get(base) or 0) + int(float(value))
    return totals, "; ".join(problems) or None


# ---------------------------------------------------------------------------------------------


class _Sampler(threading.Thread):
    """Samples the tree under root every interval; the main thread joins it before reading."""

    def __init__(self, root: int, interval_s: float, exclude_root: bool, limit: int | None = None, on_limit=None) -> None:
        super().__init__(daemon=True)
        self.root, self.interval_s, self.exclude_root = root, interval_s, exclude_root
        self.limit, self.on_limit = limit, on_limit
        self.stop = threading.Event()
        self.peak = 0
        self.samples = 0
        self.max_processes = 0
        self.descendants: set[int] = set()
        self.hwm_kb: dict[int, int] = {}
        self.ok = False

    def tree(self, children) -> list[int]:
        pids, frontier = [self.root], [self.root]
        while frontier:
            kids = [c for p in frontier for c in children(p)]
            pids.extend(kids)
            frontier = kids
        return pids

    def run(self) -> None:
        while not self.stop.is_set():
            self.sample()
            self.stop.wait(self.interval_s)

    def sample(self) -> None:
        total, seen = 0, 0
        if MAC:
            lib = _mac()
            for pid in self.tree(lib.children):
                info = lib.rusage(pid)
                if info is not None:
                    total += info.phys_footprint
                    seen += 1
                    if pid != self.root:
                        self.descendants.add(pid)
        else:
            for pid in self.tree(_linux_children):
                if pid == self.root and self.exclude_root:
                    continue
                kb = _linux_status_kb(pid)
                if kb is not None:
                    total += kb[0] * 1024
                    self.hwm_kb[pid] = kb[1]
                    seen += 1
                    if pid != self.root:
                        self.descendants.add(pid)
        if seen:
            self.ok = True
            self.samples += 1
            self.peak = max(self.peak, total)
            self.max_processes = max(self.max_processes, seen)
            if self.limit is not None and total > self.limit and self.on_limit is not None:
                self.on_limit()


def _mach_tick_s() -> float:
    class Timebase(ctypes.Structure):
        _fields_ = [("numer", ctypes.c_uint32), ("denom", ctypes.c_uint32)]

    tb = Timebase()
    _mac().libc.mach_timebase_info(ctypes.byref(tb))
    return tb.numer / tb.denom / 1e9


def run(
    argv: list[str],
    *,
    env: dict[str, str],
    cwd: Path,
    stdout: Path,
    stderr: Path,
    timeout_s: float,
    interval_s: float = 0.01,
    counters: bool = True,
    memory_limit: int | None = None,
) -> Measurement:
    if WINDOWS:
        return _run_windows(argv, env=env, cwd=cwd, stdout=stdout, stderr=stderr, timeout_s=timeout_s,
                            interval_s=interval_s, counters=counters, memory_limit=memory_limit)
    if not (MAC or LINUX):
        raise RuntimeError("the harness measures on macOS, Linux, and Windows only")
    counter_info: dict = {"source": None, "complete": False, "reason": None}
    perf_out = None
    wrapped = list(argv)
    if counters and LINUX:
        plan, why = perf_plan()
        if plan is None:
            counter_info["reason"] = why
        else:
            perf, events = plan
            fd, perf_out = tempfile.mkstemp(prefix="hopgraph-perf-", suffix=".csv")
            os.close(fd)
            wrapped = [perf, "stat", "-x", ",", "--no-big-num", "-e", events, "-o", perf_out, "--", *argv]
            counter_info |= {"source": "perf", "scope": why}
    elif counters and MAC:
        counter_info |= {"source": "proc_pid_rusage"}
    else:
        counter_info["reason"] = "disabled"

    with open(stdout, "wb") as out, open(stderr, "wb") as err:
        start = time.perf_counter()
        proc = subprocess.Popen(wrapped, env=env, cwd=cwd, stdout=out, stderr=err, start_new_session=True)
    timed_out = threading.Event()
    over_limit = threading.Event()

    def kill(flag: threading.Event) -> None:
        flag.set()
        try:
            os.killpg(proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass

    timer = threading.Timer(timeout_s, kill, args=(timed_out,))
    timer.daemon = True
    timer.start()
    # The memory limit stands in for a machine with that much RAM: a run that exceeds it is
    # killed and recorded as such, instead of paging until the timeout.
    sampler = _Sampler(proc.pid, interval_s, exclude_root=perf_out is not None, limit=memory_limit,
                       on_limit=lambda: kill(over_limit))
    sampler.start()

    root_info = None
    try:
        if MAC:
            _mac().wait_exited_nowait(proc.pid)
            root_info = _mac().rusage(proc.pid)  # the zombie keeps its lifetime totals until reaped
        _, status, usage = os.wait4(proc.pid, 0)
        wall = time.perf_counter() - start
    finally:
        timer.cancel()
        sampler.stop.set()
        sampler.join()
    proc.returncode = os.waitstatus_to_exitcode(status)

    peak = sampler.peak if sampler.ok else None
    method = "sampled RssAnon+RssShmem (/proc/<pid>/status)" if LINUX else "sampled phys_footprint"
    if root_info is not None:
        # Exact for the root; descendants (if any) are only sampled.
        peak = max(peak or 0, root_info.lifetime_max_phys_footprint)
        method = "lifetime_max_phys_footprint (exact)" + (
            " + sampled phys_footprint of descendants" if sampler.descendants else ""
        )
    m = Measurement(
        exit_code=proc.returncode,
        timed_out=timed_out.is_set(),
        memory_limit_hit=over_limit.is_set(),
        wall_s=wall,
        user_s=usage.ru_utime,
        sys_s=usage.ru_stime,
        peak_rss_bytes=peak,
        peak_rss_method=method,
        rss_samples=sampler.samples,
        max_processes=max(sampler.max_processes, 1),
        counters=counter_info,
    )
    if MAC and counters and root_info is not None:
        if root_info.cycles == 0 or root_info.instructions == 0:
            # Virtual machines (e.g. GitHub's macOS runners) give guests no PMU; the kernel reports zeros.
            counter_info |= {
                "source": None,
                "reason": "the kernel reports zero cycles or instructions (no PMU access, e.g. a virtual machine)",
            }
        else:
            tick = _mach_tick_s()
            m.cycles, m.instructions = root_info.cycles, root_info.instructions
            complete = not sampler.descendants
            counter_info |= {
                "complete": complete,
                "p_cycles": root_info.pcycles,
                "p_instructions": root_info.pinstructions,
                "p_user_s": root_info.user_ptime * tick,
                "energy_j": root_info.energy_nj / 1e9,
            }
            if not complete:
                counter_info["reason"] = (
                    f"{len(sampler.descendants)} descendant process(es) not counted; macOS counts the root process only"
                )
    if LINUX and sampler.hwm_kb:
        # Peak RSS including file-backed pages, summed per process: a reference, not the target metric.
        counter_info["vm_hwm_bytes"] = sum(sampler.hwm_kb.values()) * 1024
    if perf_out is not None:
        try:
            text = Path(perf_out).read_text(encoding="utf-8", errors="replace")
        finally:
            os.unlink(perf_out)
        totals, problem = parse_perf_csv(text)
        m.cycles, m.instructions = totals.get("cycles"), totals.get("instructions")
        counter_info["complete"] = m.cycles is not None and m.instructions is not None
        if problem or not counter_info["complete"]:
            counter_info["reason"] = problem or "perf reported no cycles or instructions"
    return m


def _run_windows(
    argv: list[str], *, env: dict[str, str], cwd: Path, stdout: Path, stderr: Path, timeout_s: float,
    interval_s: float, counters: bool, memory_limit: int | None,
) -> Measurement:
    """`run` on Windows: the command runs in a job object (`win.Job`), which supplies the tree's
    CPU time and peak memory, enforces the timeout and the memory limit by terminating the job,
    and kills what is left when it closes."""
    from harness import win

    job = win.Job()
    try:
        with open(stdout, "wb") as out, open(stderr, "wb") as err:
            start = time.perf_counter()
            proc = subprocess.Popen(argv, env=env, cwd=cwd, stdout=out, stderr=err,
                                    creationflags=win.CREATE_SUSPENDED)
        try:
            job.start(proc)
        except BaseException:
            proc.kill()
            proc.wait()
            raise
        timed_out = threading.Event()
        over_limit = threading.Event()
        stop = threading.Event()

        def kill(flag: threading.Event) -> None:
            flag.set()
            job.terminate()

        timer = threading.Timer(timeout_s, kill, args=(timed_out,))
        timer.daemon = True
        timer.start()
        samples, max_active = 0, 1

        def sample() -> None:
            nonlocal samples, max_active
            while not stop.is_set():
                max_active = max(max_active, job.accounting().ActiveProcesses)
                samples += 1
                if memory_limit is not None and job.peak_memory() > memory_limit:
                    kill(over_limit)
                    return
                stop.wait(interval_s)

        sampler = threading.Thread(target=sample, name="job-sampler", daemon=True)
        sampler.start()
        try:
            exit_code = proc.wait()
            wall = time.perf_counter() - start
        finally:
            timer.cancel()
            stop.set()
            sampler.join()
        acct = job.accounting()
        return Measurement(
            exit_code=exit_code,
            timed_out=timed_out.is_set(),
            memory_limit_hit=over_limit.is_set(),
            wall_s=wall,
            user_s=acct.TotalUserTime / 1e7,  # 100 ns units
            sys_s=acct.TotalKernelTime / 1e7,
            peak_rss_bytes=job.peak_memory(),
            peak_rss_method="PeakJobMemoryUsed (job object: peak committed private memory of the tree, exact)",
            rss_samples=samples,
            max_processes=max_active,
            counters={"source": None, "complete": False,
                      "reason": "Windows gives user mode no per-process cycle or instruction counters"
                      if counters else "disabled"},
        )
    finally:
        job.close()
