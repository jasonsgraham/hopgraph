"""Loads the HopGraph C library (libhopgraph_c) with ctypes.

The library ships inside the wheel at hopgraph/_lib/. Developers can point
HOPGRAPH_LIBRARY at a library built in the Cargo workspace instead.
"""

import ctypes
import os
import sys
from pathlib import Path

_LIBRARY_FILENAMES = {"darwin": "libhopgraph_c.dylib", "win32": "hopgraph_c.dll"}
LIBRARY_FILENAME = _LIBRARY_FILENAMES.get(sys.platform, "libhopgraph_c.so")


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


_library = _load()
library_path: Path = _library_path()


def native_version() -> str:
    """The version reported by the loaded C library."""
    return _library.hopgraph_version().decode("utf-8")
