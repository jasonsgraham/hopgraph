"""Checks that an installed hopgraph wheel loads its bundled C library.

Run against an installed wheel, not the source tree: `python -m unittest discover -s python/tests`.
Runs on GIL and free-threaded interpreters (specs/python-runtime.md).
"""

import os
import subprocess
import sys
import sysconfig
import tempfile
import textwrap
import unittest
from pathlib import Path

import hopgraph

FREE_THREADED_BUILD = bool(sysconfig.get_config_var("Py_GIL_DISABLED"))


def run_python(code: str, env: dict | None = None) -> str:
    """Runs code in a fresh interpreter, outside the source tree, and returns its stdout."""
    with tempfile.TemporaryDirectory() as cwd:
        result = subprocess.run(
            [sys.executable, "-c", textwrap.dedent(code)],
            cwd=cwd, env=env, capture_output=True, encoding="utf-8", check=False,
        )
    if result.returncode != 0:
        raise AssertionError(f"subprocess failed:\n{result.stderr}")
    return result.stdout.strip()


class InstalledWheel(unittest.TestCase):
    def test_imported_from_installed_package_not_source_tree(self):
        source_tree = Path(__file__).resolve().parents[1] / "hopgraph"
        self.assertNotEqual(Path(hopgraph.__file__).resolve().parent, source_tree)

    @unittest.skipIf(os.environ.get("HOPGRAPH_LIBRARY"), "library path overridden")
    def test_library_is_bundled_in_the_package(self):
        package_dir = Path(hopgraph.__file__).resolve().parent
        self.assertEqual(hopgraph.library_path.resolve().parent, package_dir / "_lib")
        self.assertTrue(hopgraph.library_path.is_file())

    def test_native_version_matches_package_version(self):
        self.assertEqual(hopgraph.native_version(), hopgraph.__version__)


class LazyImport(unittest.TestCase):
    def test_import_does_not_load_the_native_library(self):
        out = run_python("""
            import hopgraph, hopgraph._native as native
            print(native._library is None)
            hopgraph.native_version()
            print(native._library is None)
        """)
        self.assertEqual(out.split(), ["True", "False"])

    @unittest.skipIf(sys.version_info < (3, 15), "__lazy_modules__ takes effect from Python 3.15")
    def test_listed_modules_stay_unloaded_until_used(self):
        out = run_python("""
            import sys
            watched = ["ctypes", "importlib.metadata", "hopgraph._native"]
            before = {m for m in watched if m in sys.modules}
            import hopgraph
            after_import = [m for m in watched if m in sys.modules and m not in before]
            hopgraph.__version__
            hopgraph.native_version()
            after_use = [m for m in watched if m in sys.modules and m not in before]
            print(after_import, sorted(after_use) == sorted(set(watched) - before))
        """)
        self.assertEqual(out, "[] True")


class Concurrency(unittest.TestCase):
    def test_concurrent_first_use_loads_the_library_once(self):
        out = run_python("""
            import threading, time
            import hopgraph._native as native

            calls = 0
            real_load = native._load
            def counting_load():
                global calls
                calls += 1
                time.sleep(0.05)  # widen the window for a racing second load
                return real_load()
            native._load = counting_load

            threads, barrier, results = 16, threading.Barrier(16), []
            def worker():
                barrier.wait()
                results.append(native.native_version())
            pool = [threading.Thread(target=worker) for _ in range(threads)]
            for t in pool: t.start()
            for t in pool: t.join()
            print(calls, len(results), len(set(results)))
        """)
        self.assertEqual(out, "1 16 1")

    @unittest.skipUnless(FREE_THREADED_BUILD, "free-threaded build only")
    def test_gil_stays_disabled_after_import_and_use(self):
        # PYTHON_GIL is removed so CPython may re-enable the GIL if an import requires it.
        env = {k: v for k, v in os.environ.items() if k != "PYTHON_GIL"}
        out = run_python("""
            import sys, threading, hopgraph
            pool = [threading.Thread(target=hopgraph.native_version) for _ in range(8)]
            for t in pool: t.start()
            for t in pool: t.join()
            print(sys._is_gil_enabled(), hopgraph.__version__ == hopgraph.native_version())
        """, env=env)
        self.assertEqual(out, "False True")


if __name__ == "__main__":
    unittest.main()
