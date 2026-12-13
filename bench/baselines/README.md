# Algorithm baselines (M0-31)

[#23](https://github.com/jasonsgraham/hopgraph/issues/23). This directory holds the NetworKit, GAPBS, and igraph measurements that PLAN.md's algorithm targets compare against. Each is a harness scenario, `bench/scenarios/<system>-<algorithm>-<dataset>.toml` (suite `baselines`). A HopGraph scenario named `hopgraph-<algorithm>-<dataset>` is compared with them through `baseline_system` checks in [`targets.toml`](../targets.toml).

| System | Version | How it runs |
| :--- | :--- | :--- |
| NetworKit | 11.3 | [`networkit_run.py`](networkit_run.py) under `bench/.venv`, 8 threads |
| igraph | 1.0.0 (python-igraph) | [`igraph_run.py`](igraph_run.py) under `bench/.venv`; igraph is single-threaded |
| GAPBS | master `941462c` (2026-10-13) | [`build-gapbs`](build-gapbs) builds it with OpenMP and GAPBS's own flags (`-O3`); `OMP_NUM_THREADS=8` |

```console
$ python3 -m venv bench/.venv && bench/.venv/bin/pip install --require-hashes -r bench/baselines/requirements.txt
$ bench/baselines/build-gapbs                    # macOS: brew install libomp
$ bench/datasets/fetch soc-LiveJournal1 com-Orkut twitter-2010 com-Friendster
$ bench/run --suite baselines                    # records every baseline (needs a quiet machine)
```

**What is timed.** Every scenario reports `reported.kernel_s`, the algorithm alone, and `reported.load_s` (GAPBS: `read_s` + `build_s`), so targets compare algorithm time with algorithm time. The harness's `wall_s` and `peak_rss_bytes` cover the whole process. Graph views follow each algorithm's definition: `input` keeps the file's direction; `undirected` is the simple undirected graph, with reciprocal and duplicate edges merged and self-loops dropped (Louvain, Leiden, k-core, triangles, betweenness, closeness, diameter, …). Randomized algorithms use seed 42. Weighted algorithms use random integer weights in [1, 255]: GAPBS's own for `sssp`, seeded ones in igraph. Single-source algorithms start from node 0 (LiveJournal) or node 1 (Orkut, whose IDs start at 1).

**Inputs.** NetworKit reads the SNAP text files (`#` comments allowed); GAPBS and igraph read the comment-free `.el` copies from the `uncomment` dataset step. All are pinned in `datasets.lock`.

**Graphs that don't fit.** `networkit-pagerank-twitter-2010` and `networkit-wcc-com-Friendster` run with `memory_limit_gb = 14`, which is what a 16 GB machine leaves to one process. Exceeding the limit is a recorded result (`outcome: memory_limit`), and it answers whether Twitter-2010 loads in NetworKit on 16 GB. The comparisons on the 64 GB secondary machine wait for it (#6).

## Coverage of the 0.1 catalog (architecture §4.1)

Datasets: LJ = soc-LiveJournal1, Orkut = com-Orkut. "—" means no baseline, for the reason given.

| Category | Algorithm | Baseline scenarios | Note |
| :--- | :--- | :--- | :--- |
| Statistics | Degree distribution, degree | `networkit-degree-distribution` (LJ) | |
| | Reciprocity, density | `igraph-reciprocity`, `igraph-density` (LJ) | |
| | Component size distribution | `networkit-wcc` (LJ, Orkut) | |
| | Average clustering, exact / sampled | `networkit-clustering-average`, `-sampled` (LJ) | exact: parallel local coefficients, averaged |
| | Degree assortativity | `networkit-assortativity` (LJ) | |
| | Diameter | `networkit-diameter` (LJ) | exact |
| | Effective diameter | `networkit-effective-diameter` (LJ) | ANF approximation, on the largest connected component (NetworKit's ANF requires a connected graph); one repetition |
| | Modularity of a partition | `networkit-modularity` (LJ) | the partition is Louvain's, computed before timing |
| | Conductance | — | neither library computes it for a whole partition |
| Traversal & paths | BFS / k-hop | `gapbs-bfs` (LJ, Orkut), `networkit-bfs` (LJ) | |
| | DFS | `igraph-dfs` (LJ) | |
| | SSSP: Dijkstra / delta-stepping / Bellman-Ford | `igraph-dijkstra`, `gapbs-sssp` (LJ, Orkut), `igraph-bellman-ford` (LJ) | |
| | A*, Yen's k shortest paths | `igraph-astar`, `igraph-k-shortest-paths` (LJ) | node 0 to node 1000, k = 10, zero heuristic |
| | All-pairs on small subgraphs | — | the catalog runs it only on small subgraphs |
| | Topological sort, DAG longest path | — | LiveJournal has cycles (`igraph-cycle-detection`) |
| | Minimum spanning forest | `networkit-spanning-forest` (LJ) | unweighted |
| Centrality | PageRank | `gapbs-pagerank` (LJ, Orkut), `networkit-pagerank` (LJ, Orkut, Twitter-2010) | 20 iterations, no tolerance stop |
| | Personalized PageRank, HITS | `igraph-personalized-pagerank`, `igraph-hits` (LJ) | |
| | ArticleRank | — | neither library |
| | Eigenvector, Katz | `networkit-eigenvector`, `networkit-katz` (LJ) | |
| | Betweenness: sampled / exact | `networkit-betweenness-sampled` (LJ) / — | KADABRA, ε = 0.01, δ = 0.1. Riondato–Kornaropoulos at ε = 0.05 did not finish in 30 min; exact runs only on small graphs |
| | Closeness, harmonic: top-k | `networkit-closeness-topk`, `networkit-harmonic-topk` (LJ) | k = 10, one repetition. NetworKit's top-k closeness did not finish in 25 min even at k = 1, so its scenario records a 60-minute `timeout` as the result |
| | Closeness: sampled / exact | `networkit-closeness-sampled` (LJ) / — | Cohen et al., 100 samples, ε = 0.1; exact runs only on small graphs |
| | Bridges, articulation points | `igraph-bridges`, `igraph-articulation-points` (LJ) | |
| Community | WCC | `gapbs-wcc` (LJ, Orkut), `networkit-wcc` (LJ, Orkut, Friendster) | |
| | SCC, label propagation, Louvain, Leiden | `networkit-scc` (LJ); `networkit-label-propagation`, `-louvain`, `-leiden` (LJ, Orkut) | |
| Structure | Triangle count / listing | `gapbs-triangles`, `networkit-triangles` (LJ, Orkut) / — | NetworKit counts inside its local clustering coefficient (its `TriangleEdgeScore` crashes on LJ) |
| | Local clustering coefficient | `networkit-clustering-average` (LJ) | same kernel |
| | k-core | `networkit-kcore` (LJ, Orkut) | |
| | k-clique counting, k ≥ 4 | — | igraph enumerates cliques one at a time, impractical at LJ scale |
| | Cycle detection | `igraph-cycle-detection` (LJ) | |
| Similarity | Jaccard (pairs) | `networkit-jaccard` (LJ) | 1M fixed random pairs; no library has top-k per node |
| | Overlap; cosine, Pearson, Euclidean; approximate KNN | — | Overlap: neither library; the others work on feature columns (the KNN target is absolute) |
| Link prediction | Common neighbors, Adamic–Adar, resource allocation, preferential attachment, total neighbors | `networkit-common-neighbors`, `-adamic-adar`, `-resource-allocation`, `-preferential-attachment`, `-total-neighbors` (LJ) | 1M fixed random pairs |
| | Same community, edge splits | — | |
| Embeddings | FastRP | — | neither library; its target is absolute |
| ML support | Neighborhood sampling | PyG (M0-34) | |
| | Random walks, subgraph sampling | — | |
