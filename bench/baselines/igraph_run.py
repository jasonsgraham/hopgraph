#!/usr/bin/env python3
"""igraph baselines (M0-31) for 0.1 algorithms NetworKit doesn't implement; single-threaded.

    igraph_run.py --algo hits --edges soc-LiveJournal1.el --directed

Reads a comment-free edge list (`.el`, from the `uncomment` dataset step). Weighted algorithms
use seeded random integer weights in [1, 255], the distribution GAPBS inserts for SSSP.
"""

from __future__ import annotations

__lazy_modules__ = ["collections.abc", "common", "numpy"]

from collections.abc import Callable

import igraph as ig  # eager: every algorithm needs it
import numpy as np

import common

SOURCE, TARGET = 0, 1_000  # fixed endpoints for single-pair path algorithms


def load(path: str, directed: bool, view: str) -> ig.Graph:
    g = ig.Graph.Read_Edgelist(path, directed=directed)
    if view == "undirected":
        g.to_undirected(mode="collapse")
        g.simplify()
    return g


def weights(g: ig.Graph) -> list[int]:
    return np.random.default_rng(common.SEED).integers(1, 256, size=g.ecount()).tolist()


def weighted(fn: Callable[[ig.Graph, list[int]], object], summarize: Callable[[object], dict]):
    def make(g):
        w = weights(g)
        return (lambda: fn(g, w)), summarize
    return make


def simple(fn: Callable[[ig.Graph], object], summarize: Callable[[object], dict]):
    def make(g):
        return (lambda: fn(g)), summarize
    return make


def finite(row: list[float]) -> int:
    return sum(1 for d in row if d != float("inf"))


ALGORITHMS: dict[str, tuple[str, Callable]] = {
    "reciprocity": ("input", simple(lambda g: g.reciprocity(), lambda r: {"reciprocity": r})),
    "density": ("input", simple(lambda g: g.density(), lambda d: {"density": d})),
    "personalized-pagerank": ("input", simple(
        lambda g: g.personalized_pagerank(reset_vertices=[SOURCE], damping=0.85),
        lambda s: {"source_score": s[SOURCE]})),
    "hits": ("input", simple(lambda g: g.hub_score(), lambda s: {"max_hub": max(s)})),
    "dfs": ("input", simple(lambda g: g.dfs(SOURCE)[0], lambda order: {"visited": len(order)})),
    "dijkstra": ("input", weighted(
        lambda g, w: g.distances(source=SOURCE, weights=w, algorithm="dijkstra")[0],
        lambda row: {"reached": finite(row)})),
    "bellman-ford": ("input", weighted(
        lambda g, w: g.distances(source=SOURCE, weights=w, algorithm="bellman_ford")[0],
        lambda row: {"reached": finite(row)})),
    "astar": ("input", weighted(
        lambda g, w: g.get_shortest_path_astar(SOURCE, TARGET, heuristics=lambda _g, _u, _v: 0, weights=w),
        lambda path: {"path_length": len(path)})),
    "k-shortest-paths": ("input", weighted(
        lambda g, w: g.get_k_shortest_paths(SOURCE, to=TARGET, k=10, weights=w),
        lambda paths: {"paths": len(paths)})),
    "bridges": ("undirected", simple(lambda g: g.bridges(), lambda b: {"bridges": len(b)})),
    "articulation-points": ("undirected", simple(lambda g: g.articulation_points(), lambda a: {"articulation_points": len(a)})),
    "cycle-detection": ("input", simple(lambda g: g.is_dag(), lambda dag: {"is_dag": int(dag)})),
}


def main() -> None:
    a = common.args(__doc__.split("\n\n")[0], list(ALGORITHMS))
    view, make = ALGORITHMS[a.algo]
    g, load_s = common.timed(lambda: load(a.edges, a.directed, view))
    kernel, summarize = make(g)
    value, kernel_s = common.timed(kernel)
    result = {"nodes": g.vcount(), "edges": g.ecount()} | summarize(value)
    common.emit(f"igraph {ig.__version__}", a.algo, load_s, kernel_s, result)


if __name__ == "__main__":
    main()
