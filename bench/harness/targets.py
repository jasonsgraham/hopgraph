"""Performance targets (bench/targets.toml), kept in sync with PLAN.md, and their evaluation.

Every row of PLAN.md's Performance Targets table has exactly one [[target]] with the same three
cells; `basis` lists the recorded runs the row was calibrated from, and `checks` make the row
machine-checkable once `scenarios` measure it.
"""

from __future__ import annotations

__lazy_modules__ = ["tomllib"]

import tomllib
from dataclasses import dataclass, field
from pathlib import Path

BENCH = Path(__file__).resolve().parent.parent
TARGETS = BENCH / "targets.toml"
PLAN = BENCH.parent / "PLAN.md"
_CHECK_KEYS = {"metric", "max", "min", "max_ratio", "min_ratio", "baseline", "baseline_system", "baseline_machine"}


class TargetError(Exception):
    pass


@dataclass
class Target:
    scenario_text: str
    dataset_text: str
    target_text: str
    needs: str
    basis: list[str] = field(default_factory=list)
    cache: str = "warm"
    scenarios: list[str] = field(default_factory=list)
    checks: list[dict] = field(default_factory=list)


def plan_rows(plan: Path = PLAN) -> list[tuple[str, str, str]]:
    """The (scenario, dataset, target) cells of PLAN.md's Performance Targets table."""
    rows, inside = [], False
    for line in plan.read_text(encoding="utf-8").splitlines():
        if line.startswith("## "):
            inside = line.strip() == "## Performance Targets"
            continue
        if inside and line.startswith("|"):
            cells = [c.strip() for c in line.strip().strip("|").split("|")]
            if cells[0] in ("Scenario", "") or set(cells[0]) <= {":", "-", " "}:
                continue
            rows.append((cells[0], cells[1], cells[2]))
    return rows


def load(path: Path = TARGETS) -> list[Target]:
    with open(path, "rb") as f:
        raw = tomllib.load(f)
    out = []
    for i, t in enumerate(raw.get("target", [])):
        unknown = set(t) - {"scenario", "dataset", "target", "needs", "basis", "cache", "scenarios", "checks"}
        if unknown:
            raise TargetError(f"targets.toml target {i + 1}: unknown key(s) {sorted(unknown)}")
        for c in t.get("checks", []):
            bad = set(c) - _CHECK_KEYS
            bounds = {"max", "min", "max_ratio", "min_ratio"} & set(c)
            ratio = "max_ratio" in c or "min_ratio" in c
            baselines = len({"baseline", "baseline_system"} & set(c))
            if bad or "metric" not in c or len(bounds) != 1 or baselines != (1 if ratio else 0):
                raise TargetError(f"targets.toml target {i + 1} ({t.get('scenario')}): bad check {c}")
        out.append(Target(
            scenario_text=t["scenario"], dataset_text=t["dataset"], target_text=t["target"], needs=t["needs"],
            basis=t.get("basis", []), cache=t.get("cache", "warm"), scenarios=t.get("scenarios", []),
            checks=t.get("checks", []),
        ))
    return out


def sync_problems(targets: list[Target], rows: list[tuple[str, str, str]]) -> list[str]:
    have = [(t.scenario_text, t.dataset_text, t.target_text) for t in targets]
    problems = [f"PLAN.md row missing from targets.toml: {r}" for r in rows if r not in have]
    problems += [f"targets.toml row not in PLAN.md: {h}" for h in have if h not in rows]
    if len(set(have)) != len(have):
        problems.append("targets.toml has duplicate rows")
    return problems


def evaluate(t: Target, machine: str, latest: dict) -> list[tuple[str, str, str]]:
    """(scenario, status, detail) per measuring scenario; status is pass, FAIL, or no result."""
    out = []
    for sid in t.scenarios:
        run = latest.get((machine, sid, t.cache))
        if run is None:
            out.append((sid, "no result", f"no {t.cache}-cache run on {machine}"))
            continue
        status, details = "pass", []
        for c in t.checks:
            value = run["summary"].get(c["metric"], {}).get("median")
            if value is None:
                status, detail = "FAIL", f"{c['metric']} not measured"
            elif ratio_check(c):
                base_machine = c.get("baseline_machine", machine)
                base_id, base = baseline_of(c, sid, base_machine, t.cache, latest)
                if base is None or c["metric"] not in base["summary"]:
                    status = "no result" if status == "pass" else status
                    details.append(f"no {base_id} baseline on {base_machine}")
                    continue
                ratio = value / base["summary"][c["metric"]]["median"]
                ok = ratio <= c["max_ratio"] if "max_ratio" in c else ratio >= c["min_ratio"]
                bound = f"<= {c['max_ratio']}" if "max_ratio" in c else f">= {c['min_ratio']}"
                detail = f"{c['metric']} {ratio:.3g}x {base_id} ({bound})"
                status = status if ok else "FAIL"
            else:
                ok = value <= c["max"] if "max" in c else value >= c["min"]
                bound = f"<= {c['max']:g}" if "max" in c else f">= {c['min']:g}"
                detail = f"{c['metric']} {value:.4g} ({bound})"
                status = status if ok else "FAIL"
            details.append(detail)
        out.append((sid, status, "; ".join(details) + f" [{run['run_id']}]"))
    return out


def ratio_check(c: dict) -> bool:
    return "max_ratio" in c or "min_ratio" in c


def baseline_of(c: dict, sid: str, machine: str, cache: str, latest: dict) -> tuple[str, dict | None]:
    """The baseline run a ratio check compares with. `baseline` names a scenario; `baseline_system`
    (one system or a list, first measured wins) swaps the measured scenario's system prefix:
    `hopgraph-pagerank-com-Orkut` against `networkit-pagerank-com-Orkut`."""
    if "baseline" in c:
        return c["baseline"], latest.get((machine, c["baseline"], cache))
    systems = c["baseline_system"] if isinstance(c["baseline_system"], list) else [c["baseline_system"]]
    rest = sid.split("-", 1)[1] if "-" in sid else sid
    ids = [f"{system}-{rest}" for system in systems]
    for bid in ids:
        run = latest.get((machine, bid, cache))
        if run is not None:
            return bid, run
    return " or ".join(ids), None
