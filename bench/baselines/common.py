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


def splitmix_seeds(pool: list[int], n: int, seed: int) -> list[int]:
    """The factorized spike's seed sequence (spikes/factorized, `seeds`), so both measure the same
    queries: splitmix64 from `seed`, each draw indexing `pool` (with replacement)."""
    mask = (1 << 64) - 1
    x, out = seed, []
    for _ in range(n):
        x = (x + 0x9E3779B97F4A7C15) & mask
        z = ((x ^ (x >> 31)) * 0xBF58476D1CE4E5B9) & mask
        out.append(pool[(z ^ (z >> 29)) % len(pool)])
    return out


def percentile(sorted_ms: list[float], p: float) -> float:
    """Nearest rank, as in the factorized spike."""
    rank = -(-p * len(sorted_ms) // 100)
    return sorted_ms[min(max(int(rank), 1), len(sorted_ms)) - 1]


def median_degree_seeds(degrees: list[int], n: int, seed: int) -> tuple[int, list[int]]:
    """The k-hop seeds (bench/baselines/README.md): nodes whose out-degree is the element at rank
    len/2 of the sorted degrees, in id order, sampled by `splitmix_seeds`. `degrees[i]` is node i's."""
    median = sorted(degrees)[len(degrees) // 2]
    return median, splitmix_seeds([i for i, d in enumerate(degrees) if d == median], n, seed)


def top_node(degrees: list[int]) -> tuple[int, int]:
    """The highest out-degree node, the smallest id on ties, and its degree."""
    best = max(range(len(degrees)), key=lambda i: (degrees[i], -i))
    return best, degrees[best]
