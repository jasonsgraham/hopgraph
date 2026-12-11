"""Checks that an installed hopgraph wheel loads its bundled C library.

Run against an installed wheel, not the source tree: `python -m unittest discover -s python/tests`.
"""

import os
import unittest
from pathlib import Path

import hopgraph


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


if __name__ == "__main__":
    unittest.main()
