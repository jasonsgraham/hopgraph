#!/usr/bin/env python3
"""NetworKit baselines (M0-31): one algorithm on one edge list, timed apart from loading.

    networkit_run.py --algo pagerank --edges soc-LiveJournal1.txt --directed [--threads 8]

Runs under bench/.venv (bench/baselines/requirements.txt). Each algorithm declares the graph view
it needs: `input` (as the file says, directed or not) or `undirected` (simple undirected:
reciprocal and duplicate edges merged, self-loops dropped).
"""

from __future__ import annotations

__lazy_modules__ = ["collections.abc", "common", "numpy"]

from collections.abc import Callable

import networkit as nk  # eager: every algorithm needs it
import numpy as np

import common


def edges_from_text(path: str, directed: bool) -> nk.Graph:
    with open(path, encoding="ascii", errors="replace") as f:
        sep = "\t" if "\t" in f.read(4096) else " "
    return nk.graphio.EdgeListReader(sep, 0, "#", continuous=True, directed=directed).read(path)


def load(path: str, directed: bool, view: str) -> nk.Graph:
    if view == "input":
        return edges_from_text(path, directed)
    g = edges_from_text(path, False)
    g.removeMultiEdges()
    g.removeSelfLoops()
    return g


def pairs(n: int, count: int = 1_000_000) -> list[tuple[int, int]]:
    """Fixed random candidate pairs for the link-prediction indices."""
    rng = np.random.default_rng(common.SEED)
    p = rng.integers(0, n, size=(count, 2))
    return [(int(u), int(v)) for u, v in p if u != v]


def pagerank(g):
    pr = nk.centrality.PageRank(g, damp=0.85, tol=1e-300, distributeSinks=nk.centrality.SinkHandling.NO_SINK_HANDLING)
    pr.maxIterations = 20
    return (lambda: pr.run()), (lambda _: {"iterations": pr.numberOfIterations(), "top_node": pr.ranking()[0][0]})


def components(g):
    cc = (nk.components.WeaklyConnectedComponents if g.isDirected() else nk.components.ConnectedComponents)(g)

    def summary(_):
        sizes = sorted(cc.getComponentSizes().values(), reverse=True)
        return {"components": cc.numberOfComponents(), "largest_component": sizes[0]}

    return (lambda: cc.run()), summary


def community(cls):
    def make(g):
        algo = cls(g)
        return (lambda: algo.run()), (lambda _: {"communities": algo.getPartition().numberOfSubsets()})
    return make


def kcore(g):
    algo = nk.centrality.CoreDecomposition(g)
    return (lambda: algo.run()), (lambda _: {"max_core": algo.maxCoreNumber()})


def triangles(g):
    # NetworKit counts triangles per node inside the local clustering coefficient (turbo mode);
    # TriangleEdgeScore crashes on LiveJournal (spikes/csr/README.md).
    algo = nk.centrality.LocalClusteringCoefficient(g, turbo=True)

    def summary(_):
        lcc = np.array(algo.scores())
        deg = np.array([g.degree(u) for u in range(g.numberOfNodes())], dtype=np.float64)
        return {"triangles": int(np.rint(lcc * deg * (deg - 1) / 2).sum()) // 3}

    return (lambda: algo.run()), summary


def betweenness_sampled(g):
    # KADABRA (adaptive sampling), ε = 0.01, δ = 0.1. Riondato–Kornaropoulos at ε = 0.05 did not
    # finish in 30 minutes on LiveJournal; KADABRA takes seconds at the tighter ε.
    algo = nk.centrality.KadabraBetweenness(g, 0.01, 0.1)
    return (lambda: algo.run()), (lambda _: {"samples": algo.getNumberOfIterations()})


def topk(cls):
    def make(g):
        algo = cls(g, k=10)
        return (lambda: algo.run()), (lambda _: {"top_node": algo.topkNodesList()[0]})
    return make


def bfs(g):
    algo = nk.distance.BFS(g, 0, storePaths=False)

    def summary(_):
        d = np.array(algo.getDistances())
        return {"reached": int((d <= g.numberOfNodes()).sum())}

    return (lambda: algo.run()), summary


def plain(factory: Callable[[nk.Graph], object], summarize: Callable[[object], dict]):
    def make(g):
        algo = factory(g)
        return (lambda: algo.run()), (lambda _: summarize(algo))
    return make


def degree_distribution(g):
    algo = nk.centrality.DegreeCentrality(g)
    return (lambda: algo.run()), (lambda _: {"max_degree": int(max(algo.scores()))})


def clustering_average(g):
    # Exact: NetworKit's parallel local coefficients, averaged (its sequentialAvgLocal is serial).
    algo = nk.centrality.LocalClusteringCoefficient(g, turbo=True)

    def kernel():
        algo.run()
        return float(np.mean(algo.scores()))

    return kernel, (lambda v: {"average_clustering": v})


def clustering_average_sampled(g):
    return (lambda: nk.globals.ClusteringCoefficient.approxAvgLocal(g, 1_000_000)), (lambda v: {"average_clustering": v})


def assortativity(g):
    degrees = [float(g.degree(u)) for u in range(g.numberOfNodes())]
    algo = nk.correlation.Assortativity(g, degrees)
    return (lambda: algo.run()), (lambda _: {"assortativity": algo.getCoefficient()})


def diameter(g):
    algo = nk.distance.Diameter(g, algo=nk.distance.DiameterAlgo.EXACT)
    return (lambda: algo.run()), (lambda _: {"diameter": algo.getDiameter()[0]})


def effective_diameter(g):
    # NetworKit's ANF runs only on connected graphs: use the largest component, extracted untimed.
    lcc = nk.components.ConnectedComponents.extractLargestConnectedComponent(g, compactGraph=True)
    algo = nk.distance.EffectiveDiameterApproximation(lcc)
    return (lambda: algo.run()), (lambda _: {"effective_diameter": algo.getEffectiveDiameter(), "component_nodes": lcc.numberOfNodes()})


def modularity(g):
    nk.engineering.setSeed(common.SEED, False)
    partition = nk.community.detectCommunities(g, algo=nk.community.PLM(g), inspect=False)
    m = nk.community.Modularity()
    return (lambda: m.getQuality(partition, g)), (lambda q: {"modularity": q, "communities": partition.numberOfSubsets()})


def link_prediction(cls):
    def make(g):
        candidates = pairs(g.numberOfNodes())
        index = cls(g)
        return (lambda: index.runOn(candidates)), (lambda scores: {"pairs": len(scores)})
    return make


ALGORITHMS: dict[str, tuple[str, Callable]] = {
    # PLAN.md target rows 9, 10, 12
    "pagerank": ("input", pagerank),
    "wcc": ("input", components),
    "louvain": ("undirected", community(nk.community.PLM)),
    "leiden": ("undirected", community(nk.community.ParallelLeiden)),
    "label-propagation": ("undirected", community(nk.community.PLP)),
    "kcore": ("undirected", kcore),
    "triangles": ("undirected", triangles),
    # row 13
    "betweenness-sampled": ("undirected", betweenness_sampled),
    "closeness-topk": ("undirected", topk(nk.centrality.TopCloseness)),
    "harmonic-topk": ("undirected", topk(nk.centrality.TopHarmonicCloseness)),
    "closeness-sampled": ("undirected", plain(lambda g: nk.centrality.ApproxCloseness(g, 100), lambda a: {"top_node": a.ranking()[0][0]})),
    # row 14: remaining 0.1 algorithms NetworKit implements
    "bfs": ("input", bfs),
    "degree-distribution": ("input", degree_distribution),
    "clustering-average": ("undirected", clustering_average),
    "clustering-average-sampled": ("undirected", clustering_average_sampled),
    "assortativity": ("undirected", assortativity),
    "diameter": ("undirected", diameter),
    "effective-diameter": ("undirected", effective_diameter),
    "modularity": ("undirected", modularity),
    "eigenvector": ("undirected", plain(nk.centrality.EigenvectorCentrality, lambda a: {"top_node": a.ranking()[0][0]})),
    "katz": ("input", plain(nk.centrality.KatzCentrality, lambda a: {"top_node": a.ranking()[0][0]})),
    "scc": ("input", plain(nk.components.StronglyConnectedComponents, lambda a: {"components": a.numberOfComponents()})),
    "spanning-forest": ("undirected", plain(nk.graph.SpanningForest, lambda a: {"forest_edges": a.getForest().numberOfEdges()})),
    "common-neighbors": ("undirected", link_prediction(nk.linkprediction.CommonNeighborsIndex)),
    "adamic-adar": ("undirected", link_prediction(nk.linkprediction.AdamicAdarIndex)),
    "resource-allocation": ("undirected", link_prediction(nk.linkprediction.ResourceAllocationIndex)),
    "preferential-attachment": ("undirected", link_prediction(nk.linkprediction.PreferentialAttachmentIndex)),
    "total-neighbors": ("undirected", link_prediction(nk.linkprediction.TotalNeighborsIndex)),
    "jaccard": ("undirected", link_prediction(nk.linkprediction.JaccardIndex)),
}


def main() -> None:
    a = common.args(__doc__.split("\n\n")[0], list(ALGORITHMS))
    nk.engineering.setNumberOfThreads(a.threads)
    nk.engineering.setSeed(common.SEED, False)
    view, make = ALGORITHMS[a.algo]
    g, load_s = common.timed(lambda: load(a.edges, a.directed, view))
    kernel, summarize = make(g)
    value, kernel_s = common.timed(kernel)
    result = {"nodes": g.numberOfNodes(), "edges": g.numberOfEdges()} | summarize(value)
    common.emit(f"networkit {nk.__version__}", a.algo, load_s, kernel_s, result)


if __name__ == "__main__":
    main()
