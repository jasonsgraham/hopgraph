"""Results history: one JSON line per run in bench/results/history/<machine>.jsonl (committed).

A run is one scenario in one cache mode on one machine: its repetitions, their summary, and the
provenance needed to cite it (bench/harness.md, "Results history").
"""

from __future__ import annotations

__lazy_modules__ = ["json", "statistics"]

import json
import statistics
from pathlib import Path

SCHEMA = 1
HISTORY = Path(__file__).resolve().parent.parent / "results" / "history"


def derive(rep: dict, work: dict[str, int]) -> dict:
    """Throughput and counters per unit of work, from one repetition's measurements."""
    out = {}
    wall = rep.get("wall_s")
    for unit, n in work.items():  # unit is "bytes" or "edges"
        singular = unit[:-1]
        if wall:
            out[f"{unit}_per_s"] = n / wall
        for counter in ("cycles", "instructions"):
            if rep.get(counter) is not None and rep.get("counters", {}).get("complete"):
                out[f"{counter}_per_{singular}"] = rep[counter] / n
    return out


def numeric_metrics(rep: dict) -> dict[str, float]:
    """The summarized metrics of a repetition: measured, derived, and command-reported ones."""
    out = {
        k: float(v) for k, v in rep.items()
        if isinstance(v, (int, float)) and not isinstance(v, bool) and k not in ("exit_code", "rss_samples", "max_processes")
    }
    out |= {f"reported.{k}": float(v) for k, v in rep.get("reported", {}).items()}
    return out


def summarize(reps: list[dict]) -> dict[str, dict[str, float]]:
    """Median, min, max, and median absolute deviation of every metric present in all reps."""
    per_rep = [numeric_metrics(r) for r in reps]
    keys = set.intersection(*(set(m) for m in per_rep)) if per_rep else set()
    out = {}
    for k in sorted(keys):
        values = [m[k] for m in per_rep]
        med = statistics.median(values)
        out[k] = {
            "median": med, "min": min(values), "max": max(values),
            "mad": statistics.median(abs(v - med) for v in values),
        }
    return out


def append(record: dict, machine: str, directory: Path = HISTORY) -> Path:
    directory.mkdir(parents=True, exist_ok=True)
    path = directory / f"{machine}.jsonl"
    with open(path, "a", encoding="utf-8", newline="\n") as f:
        f.write(json.dumps(record, sort_keys=True, separators=(",", ":")) + "\n")
    return path


def load(directory: Path = HISTORY) -> list[dict]:
    records: list[dict] = []
    for path in sorted(directory.glob("*.jsonl")):
        with open(path, encoding="utf-8") as f:
            records.extend(json.loads(line) for line in f if line.strip())
    return records


def latest(records: list[dict]) -> dict[tuple[str, str, str], dict]:
    """The newest run per (machine, scenario, cache)."""
    out: dict[tuple[str, str, str], dict] = {}
    for r in sorted(records, key=lambda r: r["run_id"]):
        out[(r["machine"], r["scenario"], r["cache"])] = r
    return out
