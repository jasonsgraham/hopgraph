"""Tests for .github/scripts/check-python: python3 -m unittest discover -s .github/scripts"""

import importlib.machinery
import importlib.util
import tempfile
import textwrap
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
_loader = importlib.machinery.SourceFileLoader("check_python", str(HERE / "check-python"))
_spec = importlib.util.spec_from_loader("check_python", _loader)
assert _spec is not None
check = importlib.util.module_from_spec(_spec)
_loader.exec_module(check)


class CheckPython(unittest.TestCase):
    def setUp(self):
        self.tmp = Path(tempfile.mkdtemp())

    def findings(self, source: str, name: str = "mod.py", package: bool = False) -> list[str]:
        directory = self.tmp / "pkg" if package else self.tmp
        directory.mkdir(exist_ok=True)
        if package:
            (directory / "__init__.py").write_text("", encoding="utf-8")
            check.PACKAGE_ROOT = directory  # type: ignore[attr-defined]
        path = directory / name
        path.write_text(textwrap.dedent(source), encoding="utf-8")
        return check.check_file(path)

    def rules(self, source: str, **kwargs) -> list[str]:
        return sorted(f.split(": ")[1] for f in self.findings(source, **kwargs))

    def test_clean_module_passes(self):
        self.assertEqual(self.findings('''
            """Doc."""
            from __future__ import annotations

            __lazy_modules__ = ["json", "pathlib"]

            import json
            import os
            from pathlib import Path

            HOME = os.environ.get("HOME")

            def load(p: Path) -> dict:
                with open(p, encoding="utf-8") as f:
                    return json.load(f)
        '''), [])

    def test_syntax_newer_than_311(self):
        self.assertEqual(self.rules("type Alias = int\n"), ["syntax"])
        self.assertEqual(self.rules("lazy import json\n"), ["syntax"])
        self.assertEqual(self.rules("x = [*a for a in b]\n"), ["syntax"])

    def test_unused_import_must_be_listed_or_marked_eager(self):
        self.assertEqual(self.rules("import json\n\ndef f():\n    return json\n"), ["lazy-modules"])
        self.assertEqual(self.rules("import json  # eager: registers a codec\n\ndef f():\n    return json\n"), [])

    def test_startup_modules_and_test_files_need_no_listing(self):
        self.assertEqual(self.rules("import os\nimport sys\n\ndef f():\n    return os, sys\n"), [])
        self.assertEqual(self.rules("import json\n\ndef f():\n    return json\n", name="test_x.py"), [])

    def test_listed_module_used_while_the_module_executes(self):
        source = '''
            __lazy_modules__ = ["functools"]

            import functools

            @functools.cache
            def f():
                return 1
        '''
        self.assertEqual(self.rules(source), ["lazy-modules"])

    def test_annotations_count_as_module_execution_without_future_annotations(self):
        evaluated = '__lazy_modules__ = ["pathlib"]\n\nfrom pathlib import Path\n\ndef f(p: Path):\n    return p\n'
        self.assertEqual(self.rules(evaluated), ["lazy-modules"])
        self.assertEqual(self.rules("from __future__ import annotations\n\n" + evaluated), [])

    def test_listed_module_imported_in_try_or_not_at_all(self):
        in_try = '__lazy_modules__ = ["json"]\n\ntry:\n    import json\nexcept ImportError:\n    json = None\n'
        self.assertEqual(self.rules(in_try), ["lazy-modules"])
        self.assertEqual(self.rules('__lazy_modules__ = ["json"]\n'), ["lazy-modules"])

    def test_lazy_modules_must_be_a_literal_list_before_other_imports(self):
        misplaced = 'import os\n__lazy_modules__ = ["json"]\nimport json\n\ndef f():\n    return os, json\n'
        self.assertEqual(self.rules(misplaced), ["lazy-modules"])
        computed = 'NAMES = ["json"]\n__lazy_modules__ = NAMES\n'
        self.assertIn("lazy-modules", self.rules(computed))

    def test_relative_imports_resolve_to_qualified_names(self):
        source = '__lazy_modules__ = ["pkg._impl"]\n\nfrom ._impl import thing\n\ndef f():\n    return thing\n'
        self.assertEqual(self.rules(source, package=True), [])

    def test_text_io_needs_an_encoding(self):
        source = '''
            import subprocess
            from pathlib import Path

            def f(p: Path):
                open(p)
                open(p, "w")
                p.read_text()
                p.write_text("x")
                subprocess.run(["ls"], text=True)
                open(p, "rb")
                open(p, encoding="utf-8")
                p.read_text(encoding="utf-8")
                subprocess.run(["ls"], text=True, encoding="utf-8")
        '''
        rules = self.rules(source)
        self.assertEqual(rules.count("encoding"), 5)

    def test_pydll_is_rejected(self):
        self.assertEqual(self.rules("import ctypes\n\nLIB = ctypes.PyDLL('x')\n"), ["pydll"])

    def test_optional_dependency_at_package_module_scope(self):
        self.assertEqual(self.rules("import numpy\n\nX = numpy.zeros(1)\n", package=True, name="m.py"), ["optional-dep"])
        self.assertEqual(self.rules("def f():\n    import numpy\n    return numpy\n", package=True, name="m.py"), [])


if __name__ == "__main__":
    unittest.main()
