"""Wheel build hook: compile the HopGraph C library and pack it into the wheel.

The package talks to the engine through the C ABI with ctypes and never links libpython
(architecture §6.3), so one wheel serves every CPython version: it is tagged
py3-none-<platform>.

Environment:
  HOPGRAPH_PREBUILT_LIB   Use this already-built library instead of running cargo.
  HOPGRAPH_CARGO_PROFILE  Cargo profile to build (default: release).
  CARGO_TARGET_DIR        Honored when locating the built library.
"""

__lazy_modules__ = ["pathlib", "platform", "subprocess", "sysconfig"]

import os
import platform
import subprocess
import sys
import sysconfig
from pathlib import Path

from hatchling.builders.hooks.plugin.interface import BuildHookInterface

LIBRARY_FILENAMES = {"darwin": "libhopgraph_c.dylib", "win32": "hopgraph_c.dll"}


def library_filename() -> str:
    return LIBRARY_FILENAMES.get(sys.platform, "libhopgraph_c.so")


def platform_tag() -> str:
    """Wheel platform tag for the library cargo builds on this machine.

    On macOS, sysconfig reports the Python build's platform (often a universal2
    installer), but the library is single-architecture and built for rustc's
    deployment target, so the tag is derived from those instead.
    """
    if sys.platform == "darwin":
        arch = platform.machine()
        target = os.environ.get("MACOSX_DEPLOYMENT_TARGET") or ("11.0" if arch == "arm64" else "10.12")
        major, minor = (target.split(".") + ["0"])[:2]
        return f"macosx_{major}_{minor}_{arch}"
    return sysconfig.get_platform().replace("-", "_").replace(".", "_")


class CustomBuildHook(BuildHookInterface):
    def initialize(self, version, build_data):
        if self.target_name != "wheel":
            return
        workspace = Path(self.root).resolve().parent
        prebuilt = os.environ.get("HOPGRAPH_PREBUILT_LIB")
        if prebuilt:
            library = Path(prebuilt)
        else:
            profile = os.environ.get("HOPGRAPH_CARGO_PROFILE", "release")
            subprocess.run(
                ["cargo", "build", "--locked", "-p", "hopgraph-capi", "--profile", profile],
                cwd=workspace,
                check=True,
            )
            target_dir = Path(os.environ.get("CARGO_TARGET_DIR", workspace / "target"))
            library = target_dir / ("debug" if profile == "dev" else profile) / library_filename()
        if not library.is_file():
            raise FileNotFoundError(f"HopGraph C library not found at {library}")

        build_data["force_include"][str(library)] = f"hopgraph/_lib/{library_filename()}"
        for name in ("LICENSE", "NOTICE"):
            build_data["force_include"][str(workspace / name)] = f"hopgraph/{name}"
        build_data["pure_python"] = False
        build_data["tag"] = f"py3-none-{platform_tag()}"
