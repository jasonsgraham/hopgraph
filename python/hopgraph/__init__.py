"""HopGraph: an embedded, local-first graph database for data scientists.

Pre-alpha: this skeleton (M0-04) only loads the C library and reports its version.
The Python API described in architecture §6.3 arrives in M4.

Importing the package loads neither the C library nor any optional dependency
(specs/python-runtime.md); both happen on first use.
"""

__lazy_modules__ = ["importlib.metadata", "hopgraph._native"]

import importlib.metadata

from ._native import library_path, native_version

__all__ = ["__version__", "library_path", "native_version"]


def __getattr__(name: str) -> str:
    # The distribution version is looked up on first access. Concurrent first accesses compute
    # the same string and publish it with one assignment.
    if name == "__version__":
        version = importlib.metadata.version("hopgraph")
        globals()["__version__"] = version
        return version
    raise AttributeError(f"module 'hopgraph' has no attribute {name!r}")
