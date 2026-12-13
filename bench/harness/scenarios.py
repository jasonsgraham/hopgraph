"""Scenario files (bench/scenarios/<id>.toml): loading, validation, and command expansion.

The format is specified in bench/harness.md, "Scenario format". Inputs name datasets.lock paths, so a
scenario can only read pinned data; artifacts are files built from pinned inputs (CSR builds, for example).
"""

from __future__ import annotations

__lazy_modules__ = ["hashlib", "json", "re", "tomllib", "types"]

import hashlib
import json
import re
import tomllib
import types
from dataclasses import dataclass, field
from pathlib import Path

BENCH = Path(__file__).resolve().parent.parent
REPO = BENCH.parent
SCENARIOS = BENCH / "scenarios"
LOCK = BENCH / "datasets" / "datasets.lock"
MANIFEST = BENCH / "datasets" / "datasets.toml"
CACHE_MODES = ("cold", "warm")


class ScenarioError(Exception):
    pass


@dataclass
class Artifact:
    """Files under one data-directory path, built from pinned inputs by `build`."""

    path: str
    files: list[str]
    sources: list[str]
    build: str
    identity: str


@dataclass
class Scenario:
    id: str
    path: Path
    description: str
    system: str
    suites: list[str]
    command: list[str]
    cache: list[str]
    inputs: dict[str, str]
    artifacts: dict[str, Artifact] = field(default_factory=dict)
    version_command: list[str] | None = None
    reps: int = 5
    warmups: int = 1
    timeout_s: float = 3600
    sample_ms: float = 10
    threads: int | None = None
    counters: bool = True
    env: dict[str, str] = field(default_factory=dict)
    work_bytes: list[str] = field(default_factory=list)
    work_edges: int | str | None = None
    expect_exit: int = 0
    expect_stdout: str | None = None
    expect_outcomes: list[str] = field(default_factory=lambda: ["ok"])
    report_stdout: dict[str, str] = field(default_factory=dict)
    memory_limit_bytes: int | None = None


OUTCOMES = ("ok", "memory_limit", "timeout")

_KEYS = {
    "description", "system", "suites", "command", "cache", "inputs", "artifacts", "version_command", "reps",
    "warmups", "timeout_s", "sample_ms", "threads", "counters", "env", "work", "expect", "report", "memory_limit_gb",
}


def _need(cond: bool, path: Path, msg: str) -> None:
    if not cond:
        raise ScenarioError(f"{path.name}: {msg}")


def _str_list(v) -> bool:
    return isinstance(v, list) and all(isinstance(x, str) for x in v)


def load(path: Path) -> Scenario:
    with open(path, "rb") as f:
        raw = tomllib.load(f)
    unknown = set(raw) - _KEYS
    _need(not unknown, path, f"unknown key(s) {sorted(unknown)}")
    for key in ("description", "system", "suites", "command", "cache"):
        _need(key in raw, path, f"missing `{key}`")
    _need(isinstance(raw["description"], str) and isinstance(raw["system"], str), path, "`description` and `system` are strings")
    _need(_str_list(raw["suites"]), path, "`suites` is a list of strings")
    _need(_str_list(raw["command"]) and raw["command"], path, "`command` is a non-empty list of strings")
    _need(_str_list(raw["cache"]) and raw["cache"] and set(raw["cache"]) <= set(CACHE_MODES), path,
          f"`cache` is a non-empty subset of {list(CACHE_MODES)}")
    inputs = raw.get("inputs", {})
    _need(isinstance(inputs, dict) and all(isinstance(v, str) for v in inputs.values()), path,
          "`inputs` maps names to datasets.lock paths")
    artifacts = {name: _artifact(path, name, a) for name, a in raw.get("artifacts", {}).items()}
    _need(not set(artifacts) & set(inputs), path, "`inputs` and `artifacts` names are distinct")
    env = raw.get("env", {})
    _need(isinstance(env, dict) and all(isinstance(v, str) for v in env.values()), path, "`env` maps names to strings")
    work = raw.get("work", {})
    _need(isinstance(work, dict) and set(work) <= {"bytes", "edges"}, path, "`work` has only `bytes` and `edges`")
    work_bytes = work.get("bytes", [])
    _need(_str_list(work_bytes) and set(work_bytes) <= set(inputs) | set(artifacts), path,
          "`work.bytes` lists input and artifact names")
    work_edges = work.get("edges")
    _need(work_edges is None or isinstance(work_edges, (int, str)), path,
          "`work.edges` is an edge count or a dataset name from datasets.toml")
    expect = raw.get("expect", {})
    _need(isinstance(expect, dict) and set(expect) <= {"exit_code", "stdout_regex", "outcomes"}, path,
          "`expect` has only `exit_code`, `stdout_regex`, and `outcomes`")
    outcomes = expect.get("outcomes", ["ok"])
    _need(_str_list(outcomes) and "ok" in outcomes and set(outcomes) <= set(OUTCOMES), path,
          f"`expect.outcomes` includes \"ok\" and is a subset of {list(OUTCOMES)}")
    report = raw.get("report", {})
    _need(isinstance(report, dict) and set(report) <= {"stdout"}, path, "`report` has only `stdout`")
    report_stdout = report.get("stdout", {})
    _need(isinstance(report_stdout, dict) and all(isinstance(v, str) for v in report_stdout.values()), path,
          "`report.stdout` maps metric names to regular expressions")
    for name, pattern in report_stdout.items():
        try:
            groups = re.compile(pattern).groups
        except re.error as e:
            raise ScenarioError(f"{path.name}: report.stdout.{name}: {e}") from None
        _need(groups == 1, path, f"`report.stdout.{name}` needs exactly one capture group (the number)")
    limit = raw.get("memory_limit_gb")
    _need(limit is None or (isinstance(limit, (int, float)) and limit > 0), path, "`memory_limit_gb` is a positive number")
    for key in ("reps", "warmups", "threads"):
        _need(key not in raw or (isinstance(raw[key], int) and raw[key] >= (1 if key != "warmups" else 0)), path,
              f"`{key}` is a positive integer")
    vc = raw.get("version_command")
    _need(vc is None or (_str_list(vc) and vc), path, "`version_command` is a non-empty list of strings")
    s = Scenario(
        id=path.stem, path=path, description=raw["description"], system=raw["system"], suites=raw["suites"],
        command=raw["command"], cache=raw["cache"], inputs=inputs, artifacts=artifacts, version_command=vc,
        reps=raw.get("reps", 5), warmups=raw.get("warmups", 1), timeout_s=float(raw.get("timeout_s", 3600)),
        sample_ms=float(raw.get("sample_ms", 10)), threads=raw.get("threads"), counters=raw.get("counters", True),
        env=env, work_bytes=work_bytes, work_edges=work_edges, expect_exit=expect.get("exit_code", 0),
        expect_stdout=expect.get("stdout_regex"), expect_outcomes=outcomes, report_stdout=report_stdout,
        memory_limit_bytes=None if limit is None else int(limit * 2**30),
    )
    lock = lock_entries()
    for name, rel in inputs.items():
        _need(rel in lock, path, f"input `{name}` = {rel!r} is not pinned in datasets.lock")
    for name, a in artifacts.items():
        for rel in a.sources:
            _need(rel in lock, path, f"artifact `{name}`: source {rel!r} is not pinned in datasets.lock")
    if isinstance(work_edges, str):
        _need(work_edges in dataset_edges(), path, f"`work.edges` = {work_edges!r} is not a dataset in datasets.toml")
    return s


def _artifact(path: Path, name: str, a) -> Artifact:
    _need(isinstance(a, dict) and set(a) == {"path", "files", "from", "build", "identity"}, path,
          f"`artifacts.{name}` has exactly `path`, `files`, `from`, `build`, and `identity`")
    _need(isinstance(a["path"], str) and isinstance(a["build"], str) and isinstance(a["identity"], str), path,
          f"`artifacts.{name}`: `path`, `build`, and `identity` are strings")
    _need(_str_list(a["files"]) and a["files"], path, f"`artifacts.{name}.files` is a non-empty list of strings")
    _need(a["identity"] in a["files"], path, f"`artifacts.{name}.identity` is one of its `files`")
    _need(_str_list(a["from"]) and a["from"], path, f"`artifacts.{name}.from` lists datasets.lock paths")
    return Artifact(path=a["path"], files=a["files"], sources=a["from"], build=a["build"], identity=a["identity"])


def load_all(directory: Path = SCENARIOS) -> dict[str, Scenario]:
    return {p.stem: load(p) for p in sorted(directory.glob("*.toml"))}


_lock: dict | None = None


def lock_entries() -> dict:
    global _lock
    if _lock is None:
        _lock = json.loads(LOCK.read_text(encoding="utf-8"))["entries"]
    return _lock


def dataset_edges() -> dict[str, int]:
    with open(MANIFEST, "rb") as f:
        return {d["name"]: d["edges"] for d in tomllib.load(f)["dataset"] if "edges" in d}


@dataclass
class Resolved:
    """A scenario bound to a data directory: absolute inputs and artifacts, their pins, the files they
    consist of (for cache control), and the work done."""

    scenario: Scenario
    inputs: dict[str, Path]
    pins: dict[str, dict]
    work: dict[str, int]
    files: list[Path]


def resolve(s: Scenario, data: Path) -> Resolved:
    lock = lock_entries()
    paths, pins = {}, {}
    for name, rel in s.inputs.items():
        p = data / rel
        if not p.exists():
            raise ScenarioError(f"{s.id}: input {rel} is missing from {data}; run bench/datasets/fetch")
        pin = lock[rel]
        if p.is_file() and p.stat().st_size != pin["size"]:
            raise ScenarioError(f"{s.id}: {rel} is {p.stat().st_size} bytes, datasets.lock says {pin['size']}")
        paths[name], pins[name] = p, {"path": rel} | pin
    files = list(paths.values())
    sizes = {name: pins[name]["size"] for name in pins}
    for name, a in s.artifacts.items():
        root = data / a.path
        missing = [f for f in a.files if not (root / f).is_file()]
        if missing:
            raise ScenarioError(f"{s.id}: artifact {a.path} lacks {', '.join(missing)} in {data}; build it with: {a.build}")
        file_sizes = {f: (root / f).stat().st_size for f in a.files}
        paths[name], sizes[name] = root, sum(file_sizes.values())
        pins[name] = {
            "path": a.path, "artifact": True, "size": sizes[name], "files": file_sizes,
            "identity": {a.identity: hashlib.sha256((root / a.identity).read_bytes()).hexdigest()},
            "from": {rel: {"path": rel} | lock[rel] for rel in a.sources},
        }
        files += [root / f for f in a.files]
    work = {}
    if s.work_bytes:
        work["bytes"] = sum(sizes[n] for n in s.work_bytes)
    if s.work_edges is not None:
        work["edges"] = s.work_edges if isinstance(s.work_edges, int) else dataset_edges()[s.work_edges]
    return Resolved(s, paths, pins, work, files)


def expand(template: str, r: Resolved, *, data: Path, scratch: Path, metrics: Path) -> str:
    values = {
        "data": str(data), "repo": str(REPO), "scratch": str(scratch), "metrics": str(metrics),
        "threads": "" if r.scenario.threads is None else str(r.scenario.threads),
        "input": types.SimpleNamespace(**{k: str(v) for k, v in r.inputs.items()}),
    }
    try:
        return template.format_map(values)
    except (KeyError, AttributeError) as e:
        raise ScenarioError(f"{r.scenario.id}: unknown placeholder in {template!r}: {e}") from None
