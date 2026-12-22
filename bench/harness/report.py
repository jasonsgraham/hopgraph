"""Markdown report: every Performance Targets row against the latest results, per machine."""

from __future__ import annotations

__lazy_modules__ = ["argparse", "harness", "pathlib"]

import argparse
import sys
from pathlib import Path

from harness import history, targets


def render(records: list[dict], machines: list[str], target_list: list[targets.Target]) -> str:
    latest = history.latest(records)
    lines = ["# Performance targets", ""]
    if not machines:
        machines = sorted({r["machine"] for r in records})
    lines.append(f"Machines: {', '.join(machines) or 'none with results'}. "
                 "Status per measuring scenario: pass, FAIL, no result (scenario defined, not yet run), "
                 "or the milestone the scenario needs.")
    lines += ["", "| Scenario | Dataset | Target | Status |", "| :--- | :--- | :--- | :--- |"]
    counts = {"pass": 0, "FAIL": 0, "no result": 0, "unmeasured": 0}
    for t in target_list:
        cells = []
        if not t.scenarios:
            counts["unmeasured"] += 1
            cells.append(f"needs {t.needs}")
        for m in machines:
            for sid, status, detail in targets.evaluate(t, m, latest):
                counts[status] += 1
                cells.append(f"{m} `{sid}`: **{status}** {detail}")
        lines.append(f"| {t.scenario_text} | {t.dataset_text} | {t.target_text} | {'<br>'.join(cells)} |")
    lines += ["", "Totals: " + ", ".join(f"{k} {v}" for k, v in counts.items()), ""]
    lines += ["## Latest runs", "", "| Machine | Scenario | Cache | Run | Result |", "| :--- | :--- | :--- | :--- | :--- |"]
    from harness.runner import headline  # deferred: runner imports the measuring modules

    for (machine, sid, cache), r in sorted(latest.items()):
        if machine in machines:
            lines.append(f"| {machine} | `{sid}` | {cache} | `{r['run_id']}` | {headline(r)} |")
    return "\n".join(lines) + "\n"


def main(argv: list[str] | None = None) -> int:
    p = argparse.ArgumentParser(prog="bench/report", description=__doc__)
    p.add_argument("--machine", action="append", default=[], help="machine id (repeatable; default: all)")
    p.add_argument("--history-dir", type=Path, default=history.HISTORY, help=argparse.SUPPRESS)
    a = p.parse_args(argv)
    target_list = targets.load()
    problems = targets.sync_problems(target_list, targets.plan_rows())
    if problems:
        print("bench/report: targets.toml is out of sync with PLAN.md:\n  " + "\n  ".join(problems), file=sys.stderr)
        return 2
    # The report is UTF-8 Markdown; Windows consoles and pipes would otherwise use the ANSI code page.
    sys.stdout.buffer.write(render(history.load(a.history_dir), a.machine, target_list).encode("utf-8"))
    return 0
