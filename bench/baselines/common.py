"""Shared protocol of the baseline runners (bench/baselines/README.md).

Each runner loads one graph, times the load (`load_s`) and the algorithm alone (`kernel_s`),
prints one JSON line, and writes its numbers to $HOPGRAPH_BENCH_METRICS for the harness.
"""

from __future__ import annotations

__lazy_modules__ = ["argparse", "collections.abc", "json", "time"]

import argparse
import json
import os
import time
from collections.abc import Callable

SEED = 42


def args(description: str, algorithms: list[str]) -> argparse.Namespace:
    p = argparse.ArgumentParser(description=description)
    p.add_argument("--algo", required=True, choices=sorted(algorithms))
    p.add_argument("--edges", required=True, help="edge list: whitespace-separated src dst, '#' comments")
    p.add_argument("--directed", action="store_true", help="the file is a directed graph")
    p.add_argument("--threads", type=int, default=8)
    return p.parse_args()


def timed(fn: Callable[[], object]) -> tuple[object, float]:
    t = time.perf_counter()
    value = fn()
    return value, time.perf_counter() - t


def emit(system: str, algo: str, load_s: float, kernel_s: float, result: dict) -> None:
    record = {"system": system, "algo": algo, "load_s": load_s, "kernel_s": kernel_s, "result": result}
    print(json.dumps(record, sort_keys=True), flush=True)
    path = os.environ.get("HOPGRAPH_BENCH_METRICS")
    if path:
        numbers = {"load_s": load_s, "kernel_s": kernel_s} | {
            k: v for k, v in result.items() if isinstance(v, (int, float)) and not isinstance(v, bool)
        }
        with open(path, "w", encoding="utf-8") as f:
            json.dump(numbers, f)
