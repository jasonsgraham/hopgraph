"""Loads the HopGraph C library (libhopgraph_c) with ctypes, on first use.

The library ships inside the wheel at hopgraph/_lib/. Developers can point
HOPGRAPH_LIBRARY at a library built in the Cargo workspace instead.

Thread safety (specs/python-runtime.md): the first call from any number of threads loads the
library exactly once. Calls go through ctypes.CDLL, which releases the GIL on GIL builds.
"""

from __future__ import annotations

__lazy_modules__ = ["ctypes", "pathlib"]

import ctypes
import os
import sys
import threading
from pathlib import Path

_LIBRARY_FILENAMES = {"darwin": "libhopgraph_c.dylib", "win32": "hopgraph_c.dll"}
LIBRARY_FILENAME = _LIBRARY_FILENAMES.get(sys.platform, "libhopgraph_c.so")

_lock = threading.Lock()
_library: ctypes.CDLL | None = None


def _library_path() -> Path:
    override = os.environ.get("HOPGRAPH_LIBRARY")
    if override:
        return Path(override)
    return Path(__file__).with_name("_lib") / LIBRARY_FILENAME


def _load() -> ctypes.CDLL:
    path = _library_path()
    if not path.is_file():
        raise ImportError(
            f"HopGraph's native library was not found at {path}. Install a hopgraph wheel, "
            "or set HOPGRAPH_LIBRARY to a library built with `cargo build -p hopgraph-capi`."
        )
    library = ctypes.CDLL(str(path))
    library.hopgraph_version.argtypes = []
    library.hopgraph_version.restype = ctypes.c_char_p
    return library


def _get() -> ctypes.CDLL:
    global _library
    library = _library
    if library is None:
        with _lock:
            if _library is None:
                _library = _load()
            library = _library
    return library


def native_version() -> str:
    """The version reported by the loaded C library."""
    return _get().hopgraph_version().decode("utf-8")


def __getattr__(name: str) -> Path:
    # `library_path` is resolved on first access, so importing the module touches no files.
    if name == "library_path":
        path = _library_path()
        globals()["library_path"] = path
        return path
    raise AttributeError(f"module 'hopgraph._native' has no attribute {name!r}")
