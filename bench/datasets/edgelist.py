"""Converts NumPy arrays in .npz files for bench/datasets/fetch: edge_index to text edge lists, and
any array to its raw bytes.

Formatting integers is CPU-bound pure Python, so batches are formatted in parallel with the
executor specs/python-runtime.md prescribes for the running interpreter: threads when the GIL is
disabled, subinterpreters on GIL builds from 3.14, processes before that. Output is byte-identical
to a serial run: batches are written in input order with "\\n" line endings on every OS.

This is an importable module (not part of the `fetch` script) so subinterpreter and process
workers can import `format_pairs` by name.
"""

from __future__ import annotations

__lazy_modules__ = ["array", "ast", "collections", "concurrent.futures", "multiprocessing", "pathlib", "zipfile"]

import ast
import concurrent.futures
import multiprocessing
import os
import sys
import zipfile
from array import array
from collections import deque
from pathlib import Path

NPY_TYPES = {"i1": "b", "u1": "B", "i2": "h", "u2": "H", "i4": "i", "u4": "I", "i8": "q", "u8": "Q"}
BATCH = 1 << 20
EXECUTOR_KINDS = ("thread", "interpreter", "process", "serial")


class EdgeListError(ValueError):
    pass


# ---------------------------------------------------------------------------------------------
# Executors (specs/python-runtime.md, "Parallel work in Python")


def executor_kind() -> str:
    """The executor for CPU-bound pure-Python work on this interpreter, by runtime GIL state."""
    if not getattr(sys, "_is_gil_enabled", lambda: True)():
        return "thread"
    if sys.version_info >= (3, 14):
        return "interpreter"
    return "process"


def available_kinds() -> list[str]:
    kinds = ["thread", "process", "serial"]
    if hasattr(concurrent.futures, "InterpreterPoolExecutor"):
        kinds.insert(1, "interpreter")
    return kinds


def cpu_executor(workers: int, kind: str) -> concurrent.futures.Executor:
    if kind == "thread":
        return concurrent.futures.ThreadPoolExecutor(workers)
    if kind == "interpreter":
        # Subinterpreters start from the interpreter's initial sys.path, not this process's runtime
        # additions (a script's directory, unittest's start directory), so workers couldn't import
        # this module. The builtin exec is always importable, so it carries the path over.
        sync_path = f"import sys; sys.path[:0] = [p for p in {sys.path!r} if p not in sys.path]"
        return concurrent.futures.InterpreterPoolExecutor(  # type: ignore[attr-defined]  # 3.14+, see available_kinds()
            workers, initializer=exec, initargs=(sync_path,))
    if kind == "process":
        return concurrent.futures.ProcessPoolExecutor(workers, mp_context=multiprocessing.get_context("spawn"))
    raise ValueError(f"no executor for kind {kind!r}")


# ---------------------------------------------------------------------------------------------
# Conversion


def format_pairs(code: str, sources: bytes, targets: bytes | None) -> str:
    """Formats one batch as "src,dst" lines. `targets` is None for interleaved (src, dst) pairs.
    Module-level, with bytes arguments, so subinterpreter and process workers can run it."""
    a = array(code)
    a.frombytes(sources)
    if targets is None:
        a, b = a[0::2], a[1::2]
    else:
        b = array(code)
        b.frombytes(targets)
    if sys.byteorder == "big":  # .npy data is little-endian (checked by the caller)
        a.byteswap()
        b.byteswap()
    return "".join(map("{},{}\n".format, a, b))


def read_npy_header(f) -> tuple[str, bool, tuple[int, ...], int]:
    """Parses a .npy header; returns (descr, fortran_order, shape, header_bytes)."""
    magic = f.read(8)
    if magic[:6] != b"\x93NUMPY":
        raise EdgeListError("not a .npy array")
    len_size = 2 if magic[6] == 1 else 4
    header_len = int.from_bytes(f.read(len_size), "little")
    header = ast.literal_eval(f.read(header_len).decode("latin1"))
    return header["descr"], header["fortran_order"], tuple(header["shape"]), 8 + len_size + header_len


def skip(f, n: int) -> None:
    """Advances a zip member stream by reading. ZipExtFile.seek with two open handles on one
    stored member raises EOFError (CPython 3.12), and for deflated members it reads anyway."""
    while n:
        n -= len(read_exact(f, min(n, 16 * 2**20)))


def read_exact(f, n: int) -> bytes:
    data = f.read(n)
    if len(data) != n:
        raise EdgeListError(f"truncated array: wanted {n} bytes, got {len(data)}")
    return data


def npz_edges(npz: Path, name: str, out: Path, batch: int = BATCH, workers: int | None = None,
              kind: str = "auto") -> int:
    """Writes a 2xE or Ex2 integer array from an .npz as "src,dst" lines. Returns the edge count.

    `kind` forces an executor ("thread", "interpreter", "process", "serial"); "auto" picks one
    with executor_kind(), or runs serially when there are fewer than four batches."""
    with zipfile.ZipFile(npz) as z:
        member = f"{name}.npy"
        with z.open(member) as f:
            descr, fortran, shape, offset = read_npy_header(f)
        if descr[0] not in "<|" or descr[1:] not in NPY_TYPES:
            raise EdgeListError(f"{member}: unsupported dtype {descr!r}; expected little-endian integers")
        code, width = NPY_TYPES[descr[1:]], int(descr[2:])
        if len(shape) != 2 or 2 not in shape:
            raise EdgeListError(f"{member}: shape {shape} is not 2xE or Ex2")
        # "Planar" memory stores all sources, then all targets; otherwise (src, dst) pairs
        # interleave. A 2x2 array is read as 2xE, the PyG/OGB edge_index convention.
        if shape[0] == 2:
            edges, planar = shape[1], not fortran
        else:
            edges, planar = shape[0], fortran

        def batches():
            if planar:
                with z.open(member) as srcs, z.open(member) as dsts:
                    skip(srcs, offset)
                    skip(dsts, offset + edges * width)
                    for first in range(0, edges, batch):
                        n = min(batch, edges - first)
                        yield code, read_exact(srcs, n * width), read_exact(dsts, n * width)
            else:
                with z.open(member) as pairs:
                    skip(pairs, offset)
                    for first in range(0, edges, batch):
                        n = min(batch, edges - first)
                        yield code, read_exact(pairs, 2 * n * width), None

        workers = workers or min(8, os.cpu_count() or 1)
        if kind == "auto":
            kind = executor_kind() if edges > 4 * batch and workers > 1 else "serial"
        tmp = out.with_name(out.name + ".tmp")
        with open(tmp, "w", encoding="utf-8", newline="\n", buffering=16 * 2**20) as dst:
            if kind == "serial":
                dst.writelines(format_pairs(*args) for args in batches())
            else:
                # At most 2 * workers batches in flight bounds memory; results are written in
                # submission order, so the file is identical to a serial run.
                with cpu_executor(workers, kind) as pool:
                    pending: deque = deque()
                    for args in batches():
                        pending.append(pool.submit(format_pairs, *args))
                        if len(pending) >= 2 * workers:
                            dst.write(pending.popleft().result())
                    while pending:
                        dst.write(pending.popleft().result())
        tmp.replace(out)
        return edges


def npz_raw(npz: Path, name: str, out: Path, descr: str, shape: tuple[int, ...]) -> None:
    """Writes the data of array `name` from an .npz as raw bytes, without the .npy header, after
    checking that it is C-order with the given dtype and shape: row r of a 2-D array starts at byte
    r * shape[1] * itemsize. Streams in 16 MiB chunks, so memory stays flat for any array size."""
    member = f"{name}.npy"
    with zipfile.ZipFile(npz) as z, z.open(member) as f:
        actual_descr, fortran, actual_shape, _ = read_npy_header(f)
        if (actual_descr, actual_shape) != (descr, tuple(shape)) or (fortran and len(shape) > 1):
            raise EdgeListError(f"{member}: {actual_descr} {actual_shape}{' Fortran order' if fortran else ''}, "
                                f"expected C-order {descr} {tuple(shape)}")
        left = int(descr[2:])
        for dim in shape:
            left *= dim
        tmp = out.with_name(out.name + ".tmp")
        with open(tmp, "wb") as dst:
            while left:
                left -= dst.write(read_exact(f, min(left, 16 * 2**20)))
            if f.read(1):
                raise EdgeListError(f"{member}: data continues past {tuple(shape)}")
        tmp.replace(out)
