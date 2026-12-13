#!/usr/bin/env python3
"""Checks the CSR spike's kernels against NetworKit on one text edge list (M0-20 done-when).

    python verify/networkit_check.py --edges soc-LiveJournal1.txt --directed --csr BIN --graph DIR [--graph DIR ...]

For every built graph directory (identity and reordered builds of the same input), runs the
spike's PageRank (20 iterations), BFS (from --source), and WCC with --dump, and compares them with
NetworKit 11.3 on the same edges: PageRank by L1 distance and the top 100 ranking (NetworKit
normalizes its final vector to sum 1, so the spike's is too before comparing), BFS distances and
WCC components exactly (components as canonical labels: the smallest node ID in each). The
triangle count is compared with NetworKit's on the simple undirected graph, and with --triangles
(e.g. SNAP's published count) when given. NetworKit's triangles come from local clustering
coefficients, because its TriangleEdgeScore crashes (segfault) on LiveJournal and toUndirected
returns too few edges there. Exits 1 on any mismatch.
"""

from __future__ import annotations

__lazy_modules__ = ["argparse", "json", "pathlib", "subprocess", "tempfile", "time"]

import argparse
import json
import subprocess
import sys
import tempfile
import time
from pathlib import Path

import networkit as nk  # eager: the whole script needs it; spikes/csr/verify/requirements.txt
import numpy as np  # eager: as above


def spike(csr: str, graph: str, kernel: str, dump: Path | None, extra: list[str]) -> dict:
    cmd = [csr, "run", "--graph", graph, "--kernel", kernel, *extra] + (["--dump", str(dump)] if dump else [])
    out = subprocess.run(cmd, capture_output=True, encoding="utf-8", check=True).stdout
    return json.loads(out)


def canonical(components: list[list[int]], n: int) -> np.ndarray:
    labels = np.empty(n, dtype=np.uint32)
    for comp in components:
        labels[comp] = min(comp)
    return labels


def main() -> int:
    p = argparse.ArgumentParser()
    p.add_argument("--edges", required=True)
    p.add_argument("--directed", action="store_true")
    p.add_argument("--csr", required=True, help="the spike binary")
    p.add_argument("--graph", action="append", required=True, help="built graph directory (repeatable)")
    p.add_argument("--source", type=int, default=0)
    p.add_argument("--triangles", type=int, help="published triangle count to check too")
    a = p.parse_args()

    t = time.perf_counter()
    with open(a.edges, encoding="ascii", errors="replace") as f:
        sep = "\t" if "\t" in f.read(4096) else " "
    G = nk.graphio.EdgeListReader(sep, 0, "#", continuous=True, directed=a.directed).read(a.edges)
    n = G.numberOfNodes()
    print(f"networkit {nk.__version__}: {n:,} nodes, {G.numberOfEdges():,} edges ({time.perf_counter() - t:.0f} s)")

    pr = nk.centrality.PageRank(G, damp=0.85, tol=1e-300, distributeSinks=nk.centrality.SinkHandling.NO_SINK_HANDLING)
    pr.maxIterations = 20
    pr.run()
    ref_pr = np.array(pr.scores())
    bfs = nk.distance.BFS(G, a.source, storePaths=False)
    bfs.run()
    ref_dist = np.array(bfs.getDistances())
    ref_dist = np.where(ref_dist > n, np.uint32(0xFFFFFFFF), ref_dist).astype(np.uint32)
    cc = (nk.components.WeaklyConnectedComponents if a.directed else nk.components.ConnectedComponents)(G)
    cc.run()
    ref_wcc = canonical(cc.getComponents(), n)
    U = nk.graphio.EdgeListReader(sep, 0, "#", continuous=True, directed=False).read(a.edges)
    U.removeMultiEdges()
    U.removeSelfLoops()
    lcc = np.array(nk.centrality.LocalClusteringCoefficient(U, turbo=True).run().scores())
    deg = np.array([U.degree(u) for u in range(U.numberOfNodes())], dtype=np.float64)
    ref_tc = int(np.rint(lcc * deg * (deg - 1) / 2).sum()) // 3
    print(f"networkit reference: triangles {ref_tc:,}, components {len(set(ref_wcc.tolist())):,}, "
          f"bfs reached {(ref_dist != 0xFFFFFFFF).sum():,}")

    failures = []
    if a.triangles is not None and ref_tc != a.triangles:
        failures.append(f"networkit triangles {ref_tc} != published {a.triangles}")
    with tempfile.TemporaryDirectory() as tmp:
        d = Path(tmp)
        for graph in a.graph:
            for io, enc in (("mmap", "fixed"), ("mmap", "packed"), ("pread", "packed")):
                opts = ["--io", io, "--encoding", enc]
                tag = f"{graph} [{io}, {enc}]"
                spike(a.csr, graph, "pagerank", d / "pr", opts)
                got = np.fromfile(d / "pr", dtype="<f8")
                got = got / got.sum()
                l1 = float(np.abs(got - ref_pr).sum())
                top_ok = np.array_equal(np.argsort(-got, kind="stable")[:100], np.argsort(-ref_pr, kind="stable")[:100])
                if l1 > 1e-9 or not top_ok:
                    failures.append(f"{tag} pagerank: L1 {l1:.3g}, top-100 order {'same' if top_ok else 'differs'}")
                spike(a.csr, graph, "bfs", d / "bfs", [*opts, "--source", str(a.source)])
                if not np.array_equal(np.fromfile(d / "bfs", dtype="<u4"), ref_dist):
                    failures.append(f"{tag} bfs distances differ")
                spike(a.csr, graph, "wcc", d / "wcc", opts)
                if not np.array_equal(np.fromfile(d / "wcc", dtype="<u4"), ref_wcc):
                    failures.append(f"{tag} wcc components differ")
                tc = spike(a.csr, graph, "tc", None, opts)["result"]["triangles"]
                if tc != ref_tc:
                    failures.append(f"{tag} triangles {tc} != networkit {ref_tc}")
                print(f"checked {tag}: pagerank L1 {l1:.2e}, triangles {tc:,}")
    for f in failures:
        print("MISMATCH", f)
    print("all kernels match networkit" if not failures else f"{len(failures)} mismatch(es)")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
