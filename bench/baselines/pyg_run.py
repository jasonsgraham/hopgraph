#!/usr/bin/env python3
"""PyG in-memory sampler baseline (M0-34): one NeighborLoader epoch on ogbn-products.

    pyg_run.py --graph DIR [--fanout 15,10,5] [--batch 1024] [--threads 8]
    pyg_run.py --version

Runs under bench/.venv (bench/baselines/requirements-pyg.txt) on the arrays pyg_prepare.py writes.
Two passes over the shuffled training nodes (seed 42), each one epoch: the full loader (sampling plus
gathering every batch's features and labels, as training sees it; `kernel_s`) and sampling alone
(the same graph without node data). `NeighborLoader` runs in-process (`num_workers = 0`, its default).
"""

from __future__ import annotations

__lazy_modules__ = [
    "argparse", "common", "numpy", "pathlib", "pyg_lib", "time", "torch", "torch_geometric", "torch_geometric.data",
    "torch_geometric.loader", "torch_geometric.typing",
]

import argparse
import sys
import time
from pathlib import Path

import numpy as np
import pyg_lib
import torch
import torch_geometric
import torch_geometric.typing
from torch_geometric.data import Data
from torch_geometric.loader import NeighborLoader

import common


def epoch(loader: NeighborLoader) -> dict[str, float]:
    torch.manual_seed(common.SEED)
    ms, seeds, nodes, edges = [], 0, 0, 0
    t = time.perf_counter()
    it = iter(loader)
    while True:
        b0 = time.perf_counter()
        try:
            batch = next(it)
        except StopIteration:
            break
        ms.append((time.perf_counter() - b0) * 1e3)
        seeds += batch.batch_size
        nodes += batch.num_nodes
        edges += batch.num_edges
    seconds = time.perf_counter() - t
    ms.sort()
    return {
        "batches": len(ms), "seconds": seconds, "seeds_per_s": seeds / seconds, "nodes_per_s": nodes / seconds,
        "edges_per_s": edges / seconds, "sampled_nodes": nodes, "sampled_edges": edges,
        "p50_ms": common.percentile(ms, 50), "p95_ms": common.percentile(ms, 95),
    }


def run(a: argparse.Namespace) -> None:
    if not torch_geometric.typing.WITH_PYG_LIB:  # without pyg-lib, NeighborLoader falls back to a slower sampler
        sys.exit("pyg_run.py: pyg-lib is not importable; install bench/baselines/requirements-pyg.txt")
    torch.set_num_threads(a.threads)
    fanout = [int(f) for f in a.fanout.split(",")]
    graph = Path(a.graph)
    t = time.perf_counter()
    rowptr = torch.from_numpy(np.load(graph / "rowptr.npy"))
    col = torch.from_numpy(np.load(graph / "col.npy"))
    row = torch.repeat_interleave(torch.arange(rowptr.numel() - 1), rowptr.diff())
    edge_index = torch.stack([row, col])
    x = torch.from_numpy(np.load(graph / "x.npy"))
    y = torch.from_numpy(np.load(graph / "y.npy"))
    train = torch.from_numpy(np.load(graph / "train.npy"))
    full = Data(x=x, y=y, edge_index=edge_index)
    bare = Data(edge_index=edge_index, num_nodes=x.size(0))
    options = {"num_neighbors": fanout, "batch_size": a.batch, "input_nodes": train, "shuffle": True, "num_workers": 0}
    full_loader = NeighborLoader(full, **options)
    bare_loader = NeighborLoader(bare, **options)
    load_s = time.perf_counter() - t

    with_features = epoch(full_loader)
    sampling = epoch(bare_loader)
    result = {k: v for k, v in with_features.items() if k != "seconds"} | {
        f"sample_{k}": v for k, v in sampling.items() if k not in ("seconds", "batches")
    } | {"sample_s": sampling["seconds"], "train_nodes": train.numel(), "threads": torch.get_num_threads()}
    common.emit("pyg", "neighborloader", load_s, with_features["seconds"], result)


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--version", action="store_true", help="print the pinned versions and exit")
    p.add_argument("--graph", help="the directory pyg_prepare.py writes (ogbn-products/pyg)")
    p.add_argument("--fanout", default="15,10,5")
    p.add_argument("--batch", type=int, default=1024)
    p.add_argument("--threads", type=int, default=8)
    a = p.parse_args()
    if a.version:
        print(f"torch {torch.__version__}, torch_geometric {torch_geometric.__version__}, pyg_lib {pyg_lib.__version__}")
    elif a.graph:
        run(a)
    else:
        p.error("--graph is required")


if __name__ == "__main__":
    main()
