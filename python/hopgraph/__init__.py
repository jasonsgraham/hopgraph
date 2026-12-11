"""HopGraph: an embedded, local-first graph database for data scientists.

Pre-alpha: this skeleton (M0-04) only loads the C library and reports its version.
The Python API described in architecture §6.3 arrives in M4.
"""

from importlib.metadata import version as _distribution_version

from ._native import library_path, native_version

__version__ = _distribution_version("hopgraph")

__all__ = ["__version__", "library_path", "native_version"]
