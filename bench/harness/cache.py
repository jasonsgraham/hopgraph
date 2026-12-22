"""Page-cache control for cold and warm runs, and a residency check that proves the state.

Cold: `sync`, then drop the whole page cache (`sudo -n purge` on macOS, `drop_caches` on Linux;
bench/machines.md sets up passwordless sudo for exactly these). On Linux without that sudo rule,
`posix_fadvise(POSIX_FADV_DONTNEED)` evicts the inputs' clean pages instead. On Windows, an
elevated session empties working sets and the system file cache, then purges the standby list
(`win.purge_file_cache`).
Warm: read every input once.
Either way, `resident_fraction` measures the inputs' pages in the cache with mmap + mincore
before each repetition, and the runner rejects a repetition whose cache state is wrong. Windows
has no per-file residency query, so there the state is not verified (`resident_fraction` is None).
"""

from __future__ import annotations

__lazy_modules__ = ["ctypes", "mmap", "pathlib", "subprocess"]

import ctypes
import mmap
import os
import subprocess
import sys
from pathlib import Path

COLD_MAX = 0.01  # cold: at most 1% of input pages resident
WARM_MIN = 0.99  # warm: at least 99% resident
_SKIP = (".DS_Store",)


class CacheError(Exception):
    pass


def files(paths: list[Path]) -> list[Path]:
    """Regular files under the given files and directories, skipping macOS metadata."""
    out: list[Path] = []
    for p in paths:
        if p.is_dir():
            out.extend(
                f for f in sorted(p.rglob("*"))
                if f.is_file() and f.name not in _SKIP and not f.name.startswith("._")
            )
        else:
            out.append(p)
    return out


def drop(paths: list[Path]) -> str:
    """Evicts the page cache; returns the method used."""
    if sys.platform == "win32":
        from harness import win

        try:
            win.purge_file_cache()
        except PermissionError as e:
            raise CacheError(f"{e} (bench/machines.md, Windows)") from e
        return "empty working sets and system file cache, purge standby list"
    os.sync()
    if sys.platform == "darwin":
        r = subprocess.run(["sudo", "-n", "/usr/sbin/purge"], capture_output=True, encoding="utf-8", check=False)
        if r.returncode:
            raise CacheError(
                "cold runs need passwordless purge: "
                'echo "$USER ALL=(root) NOPASSWD: /usr/sbin/purge" | sudo tee /etc/sudoers.d/hopgraph-bench'
            )
        return "purge"
    r = subprocess.run(
        ["sudo", "-n", "/usr/bin/tee", "/proc/sys/vm/drop_caches"],
        input="3\n", capture_output=True, encoding="utf-8", check=False,
    )
    if r.returncode == 0:
        return "drop_caches"
    for f in files(paths):
        fd = os.open(f, os.O_RDONLY)
        try:
            os.posix_fadvise(fd, 0, 0, os.POSIX_FADV_DONTNEED)
        finally:
            os.close(fd)
    return "posix_fadvise(DONTNEED) on the inputs"


def warm(paths: list[Path]) -> None:
    buf = bytearray(8 * 2**20)
    for f in files(paths):
        with open(f, "rb", buffering=0) as fh:
            while fh.readinto(buf):
                pass


class _Libc:
    def __init__(self) -> None:
        libc = ctypes.CDLL(None, use_errno=True)
        libc.mmap.restype = ctypes.c_void_p
        libc.mmap.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_int, ctypes.c_int, ctypes.c_int, ctypes.c_long]
        libc.munmap.argtypes = [ctypes.c_void_p, ctypes.c_size_t]
        libc.mincore.argtypes = [ctypes.c_void_p, ctypes.c_size_t, ctypes.c_char_p]
        self.libc = libc


def _resident_pages(libc, path: Path) -> tuple[int, int]:
    size = path.stat().st_size
    if size == 0:
        return 0, 0
    pages = (size + mmap.PAGESIZE - 1) // mmap.PAGESIZE
    fd = os.open(path, os.O_RDONLY)
    try:
        addr = libc.mmap(None, size, mmap.PROT_READ, mmap.MAP_SHARED, fd, 0)
        if addr is None or addr == ctypes.c_void_p(-1).value:
            raise OSError(ctypes.get_errno(), f"mmap {path}")
        try:
            vec = ctypes.create_string_buffer(pages)
            if libc.mincore(addr, size, vec):
                raise OSError(ctypes.get_errno(), f"mincore {path}")
            # Bit 0 is "resident" on both Linux and macOS; mapping without touching faults nothing in.
            return sum(b & 1 for b in vec.raw), pages
        finally:
            libc.munmap(addr, size)
    finally:
        os.close(fd)


def resident_fraction(paths: list[Path]) -> float | None:
    """Fraction of the inputs' pages in the page cache; None when the inputs are empty or the OS
    can't tell (Windows)."""
    if sys.platform == "win32":
        return None
    libc = _Libc().libc
    resident = total = 0
    for f in files(paths):
        r, t = _resident_pages(libc, f)
        resident += r
        total += t
    return resident / total if total else None
