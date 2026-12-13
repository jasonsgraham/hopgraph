"""Runs scenarios and records them (bench/harness.md, "Running")."""

from __future__ import annotations

__lazy_modules__ = [
    "argparse", "datetime", "harness", "hashlib", "importlib.machinery", "importlib.util", "json", "pathlib", "re",
    "shutil", "subprocess", "time",
]

import argparse
import datetime
import hashlib
import importlib.machinery
import importlib.util
import json
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

from harness import cache, history, procs
from harness import scenarios as scen
from harness.scenarios import REPO, Resolved, Scenario, ScenarioError, expand, resolve

BENCH = REPO / "bench"
RAW = BENCH / "results" / "raw"
MACHINES = BENCH / "machines"


class RunFailed(Exception):
    pass


def machine_tool():
    """bench/machines/machine, imported for its fingerprint and hygiene check."""
    path = MACHINES / "machine"
    loader = importlib.machinery.SourceFileLoader("hopgraph_bench_machine", str(path))
    spec = importlib.util.spec_from_loader(loader.name, loader)
    assert spec is not None
    module = importlib.util.module_from_spec(spec)
    loader.exec_module(module)
    return module


def identify(fp: dict, registry: Path = MACHINES) -> tuple[str | None, str | None]:
    """(machine id, stale reason) of the registered machine this fingerprint matches."""
    st = fp["stable"]
    for path in sorted(registry.glob("*.json")):
        reg = json.loads(path.read_text(encoding="utf-8"))
        same = (
            reg.get("hardware_model") == st.get("hardware_model")
            and reg["cpu"]["model"] == st["cpu"]["model"]
            and reg["cpu"]["physical_cores"] == st["cpu"]["physical_cores"]
            and reg["memory_bytes"] == st["memory_bytes"]
        )
        if same:
            stale = None
            if reg["os"] != st["os"]:
                stale = f"OS changed since {path.name} was recorded ({reg['os']} -> {st['os']}); re-record it"
            return reg["id"], stale
    return None, None


def git_state() -> dict:
    def git(*args: str) -> str:
        return subprocess.run(["git", *args], cwd=REPO, capture_output=True, encoding="utf-8", check=True).stdout.strip()

    dirty = git("status", "--porcelain", "--", ".", ":(exclude)bench/results")
    return {"commit": git("rev-parse", "HEAD"), "tree": git("rev-parse", "HEAD^{tree}"), "dirty": bool(dirty)}


def recording_blockers(fp: dict, machine_id: str | None, stale: str | None, hygiene: list, git: dict) -> list[str]:
    out = []
    if machine_id is None:
        out.append("this machine matches no bench/machines/<id>.json; register it (bench/machines.md)")
    if stale:
        out.append(stale)
    out += [f"hygiene: {name} (fix: {fix})" for status, name, fix in hygiene if status == "FAIL"]
    if git["dirty"]:
        out.append("the working tree has uncommitted changes outside bench/results/; commit them first")
    return out


def version_of(s: Scenario, r: Resolved, data: Path) -> str | None:
    if not s.version_command:
        return None
    argv = [expand(a, r, data=data, scratch=data, metrics=data) for a in s.version_command]
    out = subprocess.run(argv, capture_output=True, encoding="utf-8", errors="replace", check=False, timeout=60)
    return (out.stdout or out.stderr).strip()[:500]


def run_id(s: Scenario, mode: str, now: datetime.datetime) -> str:
    return f"{now:%Y%m%dT%H%M%SZ}-{s.id}-{mode}"


def _read_metrics(path: Path) -> dict[str, float]:
    if not path.exists():
        return {}
    data = json.loads(path.read_text(encoding="utf-8"))
    if not isinstance(data, dict) or not all(
        isinstance(v, (int, float)) and not isinstance(v, bool) for v in data.values()
    ):
        raise RunFailed(f"{path.name}: metrics must be a JSON object of numbers")
    return data


def run_mode(
    s: Scenario, mode: str, data: Path, *, reps: int | None = None, log=print, raw_root: Path = RAW,
) -> tuple[dict, list[dict]]:
    """Runs one scenario in one cache mode; returns (run fields, reps). Raises RunFailed."""
    r = resolve(s, data)
    now = datetime.datetime.now(datetime.UTC)
    rid = run_id(s, mode, now)
    raw = raw_root / rid
    raw.mkdir(parents=True, exist_ok=True)
    inputs = list(r.inputs.values())
    scratch_root = data / ".bench-scratch" / rid
    base_env = dict(os.environ) | {"HOPGRAPH_DATA": str(data)}
    if s.threads is not None:
        base_env["HOPGRAPH_BENCH_THREADS"] = str(s.threads)

    def argv_env(scratch: Path, metrics: Path) -> tuple[list[str], dict[str, str]]:
        argv = [expand(a, r, data=data, scratch=scratch, metrics=metrics) for a in s.command]
        env = base_env | {k: expand(v, r, data=data, scratch=scratch, metrics=metrics) for k, v in s.env.items()}
        env["HOPGRAPH_BENCH_METRICS"] = str(metrics)
        return argv, env

    def once(label: str, measured: bool) -> dict:
        scratch = scratch_root / label
        scratch.mkdir(parents=True, exist_ok=True)
        metrics = raw / f"{label}.metrics.json"
        metrics.unlink(missing_ok=True)
        argv, env = argv_env(scratch, metrics)
        try:
            m = procs.run(
                argv, env=env, cwd=REPO, stdout=raw / f"{label}.stdout", stderr=raw / f"{label}.stderr",
                timeout_s=s.timeout_s, interval_s=s.sample_ms / 1000, counters=measured and s.counters,
                memory_limit=s.memory_limit_bytes,
            )
        finally:
            shutil.rmtree(scratch, ignore_errors=True)
        outcome = "timeout" if m.timed_out else "memory_limit" if m.memory_limit_hit else "ok"
        if outcome not in s.expect_outcomes:
            if outcome == "timeout":
                raise RunFailed(f"{rid} {label}: timed out after {s.timeout_s:g} s")
            limit = (s.memory_limit_bytes or 0) / 2**30
            raise RunFailed(f"{rid} {label}: exceeded the {limit:g} GiB memory limit")
        rep = m.as_dict()
        rep["outcome"] = outcome
        rep["reported"] = {}
        if outcome != "ok":  # an expected failure is the result; there is no output to check
            return rep
        if m.exit_code != s.expect_exit:
            tail = (raw / f"{label}.stderr").read_text(encoding="utf-8", errors="replace")[-2000:]
            raise RunFailed(f"{rid} {label}: exit code {m.exit_code}, expected {s.expect_exit}\n{tail}")
        out = (raw / f"{label}.stdout").read_text(encoding="utf-8", errors="replace")
        if s.expect_stdout is not None and not re.search(s.expect_stdout, out, re.MULTILINE):
            raise RunFailed(f"{rid} {label}: stdout does not match {s.expect_stdout!r}: {out[:300]!r}")
        rep["reported"] = _read_metrics(metrics)
        for name, pattern in s.report_stdout.items():
            found = re.search(pattern, out, re.MULTILINE)
            if found is None:
                raise RunFailed(f"{rid} {label}: report.stdout.{name}: {pattern!r} not found in stdout")
            rep["reported"][name] = float(found.group(1))
        return rep

    fields = {
        "run_id": rid, "scenario": s.id, "system": s.system, "suites": s.suites, "cache": mode,
        "scenario_sha256": hashlib.sha256(s.path.read_bytes()).hexdigest(),
        "version": version_of(s, r, data), "inputs": r.pins, "work": r.work,
        "params": {"threads": s.threads, "warmups": s.warmups if mode == "warm" else 0,
                   "command": argv_env(Path("{scratch}"), Path("{metrics}"))[0]},
        "started_at": now.isoformat(timespec="seconds"),
    }
    out: list[dict] = []
    try:
        if mode == "warm":
            cache.warm(inputs)
            for i in range(s.warmups):
                log(f"  {rid}: warm-up {i + 1}/{s.warmups}")
                once(f"warmup{i + 1}", measured=False)
        n = reps or s.reps
        for i in range(n):
            if mode == "cold":
                fields["cache_method"] = cache.drop(inputs)
            else:
                cache.warm(inputs)
                fields["cache_method"] = "read inputs"
            resident = cache.resident_fraction(inputs)
            if resident is not None:
                if mode == "cold" and resident > cache.COLD_MAX:
                    raise RunFailed(f"{rid}: {resident:.1%} of the inputs are still cached after {fields['cache_method']}")
                if mode == "warm" and resident < cache.WARM_MIN:
                    raise RunFailed(f"{rid}: only {resident:.1%} of the inputs stay cached; the inputs may not fit in memory")
            rep = once(f"rep{i + 1}", measured=True)
            rep["inputs_resident"] = resident
            rep |= history.derive(rep, r.work)
            out.append(rep)
            log(f"  {rid}: rep {i + 1}/{n} {rep['wall_s']:.3f} s"
                + (f", peak {rep['peak_rss_bytes'] / 2**20:.1f} MiB" if rep["peak_rss_bytes"] is not None else ""))
    finally:
        shutil.rmtree(scratch_root, ignore_errors=True)
        try:
            scratch_root.parent.rmdir()
        except OSError:
            pass
    return fields, out


def headline(record: dict) -> str:
    s = record["summary"]
    parts = [f"wall {s['wall_s']['median']:.3f} s (min {s['wall_s']['min']:.3f}, mad {s['wall_s']['mad']:.3f})"]
    if "peak_rss_bytes" in s:
        parts.append(f"peak {s['peak_rss_bytes']['median'] / 2**20:.1f} MiB")
    for k in ("bytes_per_s", "edges_per_s"):
        if k in s:
            parts.append(f"{s[k]['median'] / 1e9:.3f} G{k.split('_')[0]}/s" if k == "bytes_per_s"
                         else f"{s[k]['median'] / 1e6:.1f} M{k.split('_')[0]}/s")
    for k in ("cycles_per_byte", "instructions_per_byte", "cycles_per_edge", "instructions_per_edge"):
        if k in s:
            parts.append(f"{k.replace('_per_', '/')} {s[k]['median']:.3g}")
    return ", ".join(parts)


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(prog="bench/run", description="Run benchmark scenarios and record the results.")
    p.add_argument("scenario", nargs="*", help="scenario ids (bench/scenarios/<id>.toml)")
    p.add_argument("--suite", help="run every scenario in this suite")
    p.add_argument("--list", action="store_true", help="list scenarios and exit")
    p.add_argument("--cache", choices=scen.CACHE_MODES, help="only this cache mode")
    p.add_argument("--reps", type=int, help="override the repetition count (recording requires the scenario's own)")
    p.add_argument("--profile", choices=("acceptance", "gate"), default="acceptance", help="machine hygiene profile")
    p.add_argument("--data-dir", type=Path, default=Path(os.environ.get("HOPGRAPH_DATA", BENCH / "data")))
    p.add_argument("--no-history", action="store_true", help="measure without recording (no hygiene gate)")
    p.add_argument("--wait-idle", type=float, default=0, metavar="MINUTES",
                   help="before each run, wait up to this long for failing hygiene rules to pass (unattended sessions)")
    p.add_argument("--scenarios-dir", type=Path, default=scen.SCENARIOS, help=argparse.SUPPRESS)
    p.add_argument("--history-dir", type=Path, default=history.HISTORY, help=argparse.SUPPRESS)
    p.add_argument("--registry", type=Path, default=MACHINES, help=argparse.SUPPRESS)
    a = p.parse_args(argv)

    try:
        all_scenarios = scen.load_all(a.scenarios_dir)
    except ScenarioError as e:
        print(f"bench/run: {e}", file=sys.stderr)
        return 2
    if a.list:
        for sid, s in all_scenarios.items():
            print(f"{sid:40} {','.join(s.cache):10} {','.join(s.suites):20} {s.description}")
        return 0
    unknown = [x for x in a.scenario if x not in all_scenarios]
    if unknown or (not a.scenario and not a.suite):
        print(f"bench/run: unknown scenario(s) {unknown}" if unknown else "bench/run: name scenarios or --suite",
              file=sys.stderr)
        return 2
    chosen = [all_scenarios[x] for x in a.scenario] + [
        s for s in all_scenarios.values() if a.suite and a.suite in s.suites and s.id not in a.scenario
    ]
    if not chosen:
        print(f"bench/run: suite {a.suite!r} has no scenarios", file=sys.stderr)
        return 2
    record = not a.no_history
    if record and a.reps is not None:
        print("bench/run: --reps changes the measurement; use it with --no-history", file=sys.stderr)
        return 2

    tool = machine_tool()
    failures = 0
    for s in chosen:
        for mode in [m for m in s.cache if a.cache in (None, m)]:
            deadline = time.monotonic() + a.wait_idle * 60
            while True:
                fp = tool.fingerprint(a.data_dir)
                machine_id, stale = identify(fp, a.registry)
                hygiene = tool.check(fp, a.profile, 0)
                git = git_state()
                blockers = recording_blockers(fp, machine_id, stale, hygiene, git)
                only_hygiene = all(b.startswith("hygiene: ") for b in blockers)
                if not (record and blockers and only_hygiene and time.monotonic() < deadline):
                    break
                print(f"  waiting for an idle machine: {'; '.join(blockers)}", flush=True)
                time.sleep(30)
            if record and blockers:
                print("bench/run: not recording on this machine:\n  " + "\n  ".join(blockers)
                      + "\n(--no-history measures without recording)", file=sys.stderr)
                return 3
            print(f"{s.id} [{mode}] on {machine_id or 'an unregistered machine'}", flush=True)
            try:
                fields, reps = run_mode(s, mode, a.data_dir, reps=a.reps, log=lambda m: print(m, flush=True))
            except (RunFailed, ScenarioError, cache.CacheError) as e:
                print(f"FAILED {s.id} [{mode}]: {e}", file=sys.stderr, flush=True)
                failures += 1
                continue
            rec = {"schema": history.SCHEMA, "machine": machine_id, "profile": a.profile} | fields | {
                "fingerprint": fp, "hygiene": [list(row) for row in hygiene], "git": git, "reps": reps,
                "summary": history.summarize(reps),
            }
            print(f"  {headline(rec)}")
            if record:
                assert machine_id is not None
                path = history.append(rec, machine_id, a.history_dir)
                print(f"  recorded {rec['run_id']} in {path.relative_to(REPO) if path.is_relative_to(REPO) else path}")
    return 1 if failures else 0
