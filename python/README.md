# hopgraph (Python)

The `hopgraph` Python package: a thin `ctypes` wrapper over HopGraph's C library, `libhopgraph_c` (architecture §6.1, §6.3). The library doesn't link `libpython`, so one wheel, tagged `py3-none-<platform>`, serves every supported CPython version (3.11+), including free-threaded builds (3.14t+). The package is thread-safe without the GIL, and `import hopgraph` is cheap: the C library and `__version__` load on first use, and on Python 3.15+ its imports are lazy. See [specs/python-runtime.md](../specs/python-runtime.md).

**Status: skeleton (M0-04).** The package loads the library and reports its version; the Python API arrives in M4.

```python
>>> import hopgraph
>>> hopgraph.native_version()
'0.0.0'
```

## Build and test

The wheel build compiles `hopgraph-capi` with Cargo (`hatch_build.py`), so a Rust toolchain is required:

```console
$ python -m pip wheel ./python --no-deps -w dist
$ python -m pip install dist/hopgraph-*.whl
$ python -m unittest discover -s python/tests -v
```

Environment variables:

| Variable | Used by | Effect |
| :--- | :--- | :--- |
| `HOPGRAPH_PREBUILT_LIB` | wheel build | Pack this already-built library instead of running Cargo |
| `HOPGRAPH_CARGO_PROFILE` | wheel build | Cargo profile to build (default `release`) |
| `HOPGRAPH_LIBRARY` | `import hopgraph` | Load this library instead of the bundled one (development) |

Only wheels are built for now: the Rust sources live outside `python/`, so an sdist would be incomplete. Release wheels (manylinux, macOS, Windows) come with M4.
