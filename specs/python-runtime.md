# Python runtime standard

- **Status**: v0 (enforced by CI)
- **Owner**: PY
- **Issue**: #44
- **Architecture sections**: §6.3 (Python package), §6.1 (C ABI), §3.3D (cancellation and progress)

## Scope

How every piece of Python in this repository uses the CPython runtime: which interpreters it supports, how it stays correct and fast on free-threaded builds, how it uses lazy imports, which newer runtime features it adopts and how it stays compatible with Python 3.11, and how CI enforces all of it.

It covers the `hopgraph` package (`python/hopgraph/`), its build hook and tests (`python/`), and the repository tooling (`bench/`, `.github/scripts/`). It doesn't define the Python API itself (architecture §6.3, specified in M4).

## Specification

### Supported interpreters

| Interpreter | Package (`hopgraph` wheel) | Tooling | CI |
| :--- | :--- | :--- | :--- |
| CPython 3.11 to the newest release, GIL build | Supported | Supported | 3.11 and the newest release |
| CPython 3.14t and newer, free-threaded build | Supported | Supported | 3.14t and the newest free-threaded release, with the GIL disabled |
| CPython 3.13t | Not supported (free threading was experimental in 3.13, PEP 703) | Not supported | — |
| PyPy and other implementations | Not tested | Not tested | — |

- **One wheel for both builds.** The package is pure Python over a `ctypes`-loaded C library and has no CPython extension module, so its `py3-none-<platform>` wheel (M0-04) installs and runs unchanged on GIL and free-threaded interpreters. It must stay that way: a compiled extension would need separate `cp3XXt` wheels, or the free-threaded stable ABI (`abi3t`, PEP 803, 3.15+).
- **Declared support level.** The package carries the trove classifier `Programming Language :: Python :: Free Threading :: 2 - Beta`. It moves to `3 - Stable` when the M4 API ships with the concurrency tests below covering every public entry point.
- **Compatibility floor.** All Python code must run on 3.11. Syntax and standard-library APIs newer than 3.11 are allowed only behind runtime feature detection ([Newer features](#newer-runtime-features)), never unguarded.

### Free threading

#### Correctness without the GIL

The package is thread-safe on both builds: any connection, result, or object may be used from several threads at once, unless its documentation says otherwise. Tooling that uses threads follows the same rules.

- **No reliance on the GIL for atomicity.** Code must not assume that a sequence of Python operations, or a single operation on a shared mutable container, runs without interleaving. Shared mutable state is either guarded by a `threading.Lock`, or built completely and then published with a single assignment and never mutated afterwards. A pure, idempotent value (a version string, a resolved path) may be computed by several threads at once and published by assignment, since every thread computes the same value.
- **Lazy initialization** of shared state (the native library, the module-level default connection, caches) uses a lock with a re-check inside it, so concurrent first use initializes exactly once:

  ```python
  _lock = threading.Lock()
  _library = None

  def library():
      lib = _library
      if lib is None:
          with _lock:
              if _library is None:
                  _set_library(_load())
              lib = _library
      return lib
  ```

- **Iterators and generators** shared between threads are wrapped in a lock (`threading.serialize_iterator` exists only from 3.15).
- **Warnings** go through `warnings.warn`. On free-threaded builds `warnings.catch_warnings` is context-local by default (`-X context_aware_warnings`, 3.14), so code must not depend on warning filters set in another thread.

#### Native calls

- The C library is loaded with `ctypes.CDLL`, never `ctypes.PyDLL`: `CDLL` releases the GIL for the duration of each foreign call on GIL builds, so engine calls (queries, ingest, algorithms) never block other Python threads. On free-threaded builds there is no GIL to release.
- Every C ABI function the package calls must be callable concurrently from several threads (architecture §6.1). The package adds no lock around engine calls beyond what correctness of Python-side state requires.
- Callbacks from the engine into Python (`ctypes.CFUNCTYPE`: progress, cancellation) are coarse: at most one call per morsel batch or progress interval, never per row. They run on engine threads, so they follow the correctness rules above.

#### Dependencies and the GIL

- The package has no required dependencies. Optional dependencies (NumPy, PyArrow, pandas, Polars, PyTorch, SciPy, NetworkX) are imported only inside the functions that need them ([Lazy imports](#lazy-imports)).
- Importing a C extension that doesn't declare free-threading support re-enables the GIL at runtime, with a `RuntimeWarning` from CPython. HopGraph doesn't suppress the warning or force `PYTHON_GIL=0`; the user's environment decides. Code must check the **runtime** state, `getattr(sys, "_is_gil_enabled", lambda: True)()`, never the build flag `sysconfig.get_config_var("Py_GIL_DISABLED")`, whenever behavior depends on whether threads run in parallel.

#### Parallel work in Python

The package does no CPU-bound work in Python: the engine does it, in parallel, outside the GIL. Tooling picks an executor by the kind of work:

| Work | Executor |
| :--- | :--- |
| I/O-bound, or C code that releases the GIL (file and socket I/O, `hashlib` updates of 2 KiB and more, `zlib`, `compression.zstd`) | `ThreadPoolExecutor`, on every build |
| CPU-bound pure Python, GIL disabled at runtime | `ThreadPoolExecutor` |
| CPU-bound pure Python, GIL enabled, Python 3.14+ | `InterpreterPoolExecutor` (one interpreter, and one GIL, per worker) |
| CPU-bound pure Python, GIL enabled, Python 3.11–3.13 | `ProcessPoolExecutor` with the `spawn` start method |
| Less than about half a second of work | Serial |

Measured on `ref-mac` (8 workers, the edge-list formatting kernel of `bench/datasets/edgelist.py`, 20M edges, speedup over one thread of the same interpreter):

| Interpreter | Threads | Subinterpreters | Processes |
| :--- | ---: | ---: | ---: |
| 3.15.2, GIL | 1.0× | 4.0× | 2.6× |
| 3.14.10, GIL | — | 3.9× | — |
| 3.14.6t, free-threaded | 3.2× | 1.2× | — |
| 3.12.2, GIL | — | not available | 2.6× |

Subinterpreters are slow on the free-threaded build, and threads gain nothing with the GIL, so the choice follows the runtime state, not the version alone. Work submitted to subinterpreters or processes must be a module-level function of an importable `.py` module with picklable arguments (bytes, not shared arrays), and results must be gathered in submission order when output order matters. Subinterpreter workers start from the interpreter's initial `sys.path`, without the parent's runtime additions (a script's directory, a test runner's start directory), so an `InterpreterPoolExecutor` is created with `initializer=exec` and an `initargs` script that prepends the parent's `sys.path`; `ProcessPoolExecutor` with `spawn` passes `sys.path` itself. `bench/datasets/edgelist.py` implements this choice (`executor_kind`, `cpu_executor`).

#### Testing

- Package tests run on every CI platform under 3.11, the newest GIL release, 3.14t, and the newest free-threaded release. Free-threaded runs leave `PYTHON_GIL` unset, so CPython re-enables the GIL if an import requires it, and a test asserts `sys._is_gil_enabled()` is still `False` after the package is imported and used from several threads. Forcing `PYTHON_GIL=0` would hide exactly that failure.
- Every public entry point that touches shared state gets a concurrency test: at least 8 threads released together by a `threading.Barrier`, checking that results are correct and initialization happened once. On free-threaded builds these tests exercise real parallelism.
- Tooling tests run under 3.11 and the newest free-threaded release, and run every executor kind available on the interpreter, comparing its output with the serial result.

### Lazy imports

Python 3.15 adds lazy imports (PEP 810). A lazy import binds the name immediately and loads the module on first use. The `lazy` keyword is a syntax error before 3.15, so HopGraph uses the backward-compatible form, `__lazy_modules__`:

```python
"""Module docstring."""

from __future__ import annotations      # if used: __future__ imports come first

__lazy_modules__ = ["importlib.metadata", "zipfile"]

import importlib.metadata                # lazy on 3.15+, eager on 3.11–3.14
import os                                # always eager
import zipfile                           # lazy on 3.15+
```

Rules:

1. Every module-level import that the module's own execution doesn't use is listed in `__lazy_modules__`: a list of fully qualified module-name string literals, placed after the docstring and any `from __future__` imports, before the first other import. Exceptions: modules every interpreter has already imported at startup (`sys`, `os`, `time`, `abc`, `codecs`, and the other entries of `STARTUP_MODULES` in `check-python`), test files, and imports marked `# eager: <reason>` on their line (for example, an import needed for its side effect).
2. Every listed module is imported at module scope in that module, by a plain `import` or `from … import` statement that isn't inside `try`, `if`, `with`, or a function (lazy imports are only valid at module scope and outside `try`, PEP 810), and isn't a star import.
3. A listed module must not be used during module execution: a module-level use (a decorator, a default argument, a constant computed at import) would load it at once and defeat the listing. Listed modules must not be needed for an import-time side effect.
4. The `lazy` keyword is not used until the minimum supported version is 3.15.
5. **Optional third-party dependencies** are imported inside the function that uses them, never at module scope, so a missing optional package fails only the feature that needs it on every version.
6. **`import hopgraph` stays cheap**: it doesn't load the native library, which loads on first use (thread-safely, as above), and doesn't import any optional dependency. `hopgraph.__version__` is resolved on first access.

Measured with `python3.15 -X importtime`: `importlib.metadata` costs 12 ms and `ctypes` 1.6 ms to import, which is why both are listed in the package.

### Text and encodings

Python 3.15 makes UTF-8 the default text encoding (PEP 686); 3.11–3.14 use the locale's encoding, which is cp1252 on many Windows systems. Every text-mode file operation (`open`, `Path.read_text`, `Path.write_text`, `io.open`, `io.TextIOWrapper`) and every `subprocess` call in text mode (`text=True`) passes `encoding=` explicitly, normally `"utf-8"`. Repository files such as `datasets.toml` contain non-ASCII text (`Kùzu`), so this is a correctness rule, not style.

### Newer runtime features

| Feature | Since | Use in HopGraph |
| :--- | :--- | :--- |
| Free-threaded build officially supported (PEP 779) | 3.14 | Supported and tested ([above](#free-threading)) |
| `__lazy_modules__` and `lazy` imports (PEP 810) | 3.15 | `__lazy_modules__` everywhere it applies; no `lazy` keyword ([above](#lazy-imports)) |
| `concurrent.futures.InterpreterPoolExecutor` (PEP 734) | 3.14 | CPU-bound tooling on GIL builds ([above](#parallel-work-in-python)) |
| `compression.zstd`; zstd in `tarfile`, `zipfile`, `shutil` (PEP 784) | 3.14 | Tooling reads `.tar.zst` with `tarfile` when the interpreter has zstd support, and falls back to the system `tar` otherwise |
| `tarfile` extraction filters (PEP 706) | 3.12, 3.11.4 | Tooling extracts with `filter="data"` when `tarfile.data_filter` exists |
| UTF-8 default encoding (PEP 686) | 3.15 | Encodings stay explicit for 3.11–3.14 ([above](#text-and-encodings)) |
| Tachyon sampling profiler, `profiling.sampling` (PEP 799) | 3.15 | The tool for profiling Python-side overhead of the package; frame pointers (on by default in 3.15, PEP 831) let native profilers walk Python frames too |
| Experimental JIT (`PYTHON_JIT=1`) | 3.13, upgraded 3.15 | Not enabled or relied on. Hot paths are in the engine; the Python layer is thin. Benchmark fingerprints record whether it is on |
| `frozendict`, `sentinel`, unpacking in comprehensions (PEPs 814, 661, 798); `type` statements (PEP 695); t-strings (PEP 750) | 3.15, 3.12, 3.14 | Not used until the minimum supported version includes them |

Feature detection is by capability, inside the function that needs the feature: `getattr(module, "name", None)`, a `try`/`except ImportError` around a function-level import, or `sys.version_info` when the capability can't be probed. Version-gated code paths are tested on an interpreter that takes each branch.

### Benchmark fingerprints

`bench/machines/machine fingerprint` records the Python runtime alongside the toolchain: version, implementation, whether the build is free-threaded, whether the GIL is enabled at runtime, and whether the JIT is enabled. Python-level measurements are only compared between identical runtimes.

### Enforcement

| Check | Where | What it catches |
| :--- | :--- | :--- |
| `.github/scripts/check-python` | CI `lint` job, newest Python | `lazy` keyword and other post-3.11 syntax; malformed or ineffective `__lazy_modules__` (not a literal list, misplaced, entries not imported at module scope, imported inside `try`/`if`/`with`, or used during module execution); text I/O and text-mode `subprocess` without `encoding=`; `ctypes.PyDLL`; module-level imports of optional dependencies in the package |
| Byte-compiling every Python file with Python 3.11 | CI `bench-tools` job | Syntax that 3.11 can't parse |
| Package tests on 3.11, newest, 3.14t, newest free-threaded (GIL disabled, asserted) | CI `python` job, all six platforms | Free-threading regressions, GIL re-enabling imports, lazy-loading regressions |
| Tooling tests on 3.11 and newest free-threaded | CI `bench-tools` job | Every executor kind against serial output |

`check-python` covers every tracked `*.py` file and every tracked file whose first line is a Python shebang.

## Examples

Feature-detected zstd extraction (tooling):

```python
def extract(archive: Path, dest: Path) -> None:
    try:
        with tarfile.open(archive) as tar:          # 3.14+ reads .tar.zst natively
            extract_all(tar, dest)
    except tarfile.CompressionError:                # no zstd in this interpreter
        subprocess.run(["tar", "-xf", str(archive), "-C", str(dest)], check=True)
```

Executor choice (tooling):

```python
def executor_kind() -> str:
    if not getattr(sys, "_is_gil_enabled", lambda: True)():
        return "thread"
    if sys.version_info >= (3, 14):
        return "interpreter"
    return "process"
```

## Open questions

1. **Free-threaded wheel for compiled code** (PY): if the package ever needs a CPython extension module (for example a zero-copy buffer helper), ship `abi3t` (PEP 803, 3.15+) plus `cp314t` wheels, or keep the ctypes design? Decide in M4 if a need appears.
2. **Native frame pointers** (PERF): should release builds of `libhopgraph_c` keep frame pointers (`-C force-frame-pointers=yes`), so Tachyon and system profilers can walk mixed Python and Rust stacks? Measure the cost in M0-15.
3. **3.13t** (PY): left unsupported. Revisit only if users report needing it.

## Differences from architecture.md

Resolved in architecture.md by M0-43 ([#33](https://github.com/jasonsgraham/hopgraph/issues/33)); kept as the record of what changed:

| Architecture | This spec | Resolution |
| :--- | :--- | :--- |
| §6.3: "one build serves every Python version" | The same wheel also serves free-threaded 3.14t and newer, tested with the GIL disabled; the package is thread-safe without the GIL | Add free-threaded support to §6.3 |
| §6.3 doesn't say when the native library loads | Loaded on first use, thread-safely; `import hopgraph` imports no optional dependency | Add to §6.3 |
