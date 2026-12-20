# Baselines (M0-30, M0-31)

[#23](https://github.com/jasonsgraham/hopgraph/issues/23), [#22](https://github.com/jasonsgraham/hopgraph/issues/22). This directory holds the measurements that PLAN.md's targets compare against: NetworKit, GAPBS, and igraph for algorithms (M0-31), and DuckDB and DuckPGQ for property scans and k-hop queries ([below](#duckdb-and-duckpgq-m0-30)). Each is a harness scenario, `bench/scenarios/<system>-<algorithm>-<dataset>.toml` (suite `baselines`). A HopGraph scenario named `hopgraph-<algorithm>-<dataset>` is compared with them through `baseline_system` checks in [`targets.toml`](../targets.toml).

| System | Version | How it runs |
| :--- | :--- | :--- |
| NetworKit | 11.3 | [`networkit_run.py`](networkit_run.py) under `bench/.venv`, 8 threads |
| igraph | 1.0.0 (python-igraph) | [`igraph_run.py`](igraph_run.py) under `bench/.venv`; igraph is single-threaded |
| GAPBS | master `941462c` (2026-10-13) | [`build-gapbs`](build-gapbs) builds it with OpenMP and GAPBS's own flags (`-O3`); `OMP_NUM_THREADS=8` |
| DuckDB | 2.0.1 | [`duckdb_run.py`](duckdb_run.py) under `bench/.venv`, 8 threads |
| DuckPGQ | community build `7e300af593` for DuckDB 2.0.1 | the same runner; installed into `bench/.venv/duckdb-extensions` on first use, version checked on every run |

```console
$ python3 -m venv bench/.venv && bench/.venv/bin/pip install --require-hashes -r bench/baselines/requirements.txt
$ bench/baselines/build-gapbs                    # macOS: brew install libomp
$ bench/datasets/fetch soc-LiveJournal1 com-Orkut twitter-2010 com-Friendster synthetic-nodes-100M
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

## DuckDB and DuckPGQ (M0-30)

Two workloads, both on `ref-mac` (M2, 16 GB), recorded 2026-12-20; run ids are `20261220T…-<scenario>-<cache>` in `bench/results/history/ref-mac.jsonl`. Every scenario checks its exact answer: a count on the Parquet file, the total walks on the k-hop queries.

**Property scans on Parquet.** `duckdb-<query>-synthetic-nodes-100M` runs one query on the 100M-row generated node table ([`synthetic-nodes-100M`](../datasets/README.md), 3.2 GB, Snappy) through `read_parquet`, the file itself, as a user querying an attached file would. These are the baselines of the "Filter + aggregate on node properties … within 1.5× of DuckDB on the same file" target, which compares `reported.kernel_s` (the query alone, without Python start-up) with the `hopgraph-<query>-synthetic-nodes-100M` scenario of the same name. 5 repetitions, cold (page cache dropped) and warm; medians.

| Query (`--query`) | What it does | Warm | Cold | Peak memory |
| :--- | :--- | ---: | ---: | ---: |
| `scan` | count, sum, avg, min, max over four columns | 345 ms | 721 ms | 136 MiB |
| `groupby-label` | group by the 8-value string column | 152 ms | 359 ms | 96 MiB |
| `groupby-community` | group by the 1M-value integer column, top 10 | 1,186 ms | 1,318 ms | 1.4 GiB |
| `filter-agg-1pct` | `score < 0.01`, aggregate by label | 330 ms | 942 ms | 160 MiB |
| `filter-agg-10pct` | `score < 0.1`, aggregate by label | 342 ms | 916 ms | 158 MiB |
| `filter-agg-50pct` | `score < 0.5`, aggregate by label | 370 ms | 856 ms | 167 MiB |
| `filter-agg-string` | `label = 'Organization' AND active` (5.6%), by country, top 10 | 175 ms | 359 ms | 103 MiB |
| `filter-agg-id-range` | a 1M-row `id` range, by label | 18 ms | 37 ms | 77 MiB |

**k-hop counts on soc-LiveJournal1.** `duckdb-khop<k>-soc-LiveJournal1` and `duckpgq-khop<k>-…` load the `.el` edge list into an in-memory table sorted by `src` (`load_s`), then count k-hop walks from each of the factorized spike's 1,000 median out-degree seeds (out-degree 4, chosen by the same splitmix64 sequence from seed 42), one query at a time with 8 threads. The totals match the spike's exactly: 4,000, 175,297, and 14,287,738 walks. DuckDB runs SQL self-joins (`e1.dst = e2.src`); DuckPGQ runs the same pattern as a `MATCH (a)-[]->(b)-[]->(c)` chain over a vertex table of all 4.8M ids. `…-khop2-top-…` counts the 2-hop walks from the highest out-degree node (node 10009, 20,293 out-neighbors, 855,574 walks) 10 times. 3 repetitions, warm; medians of each repetition's percentiles.

| Query | DuckDB p50 / p95 / p99 | DuckPGQ p50 / p95 / p99 | PLAN target (p95) |
| :--- | ---: | ---: | ---: |
| 1-hop, 1,000 seeds | 0.50 / 0.72 / 0.79 ms | 0.96 / 1.24 / 1.48 ms | ≤ 1 ms |
| 2-hop, 1,000 seeds | 0.96 / 1.25 / 1.40 ms | 2.66 / 3.29 / 3.71 ms | ≤ 20 ms |
| 3-hop, 1,000 seeds | 2.55 / 4.47 / 6.53 ms | 6.83 / 11.23 / 14.35 ms | ≤ 100 ms |
| 2-hop from the top node | 11.2 ms | 37.1 ms | — |
| Load (`load_s`) | 1.05 s | 1.63 s (adds the vertex table and property graph) | — |

### Findings

1. **DuckDB already meets the k-hop latency targets.** Its p95s (0.72, 1.25, 4.47 ms) are inside PLAN's 1 / 20 / 100 ms, by 16× and 22× for 2 and 3 hops. A sorted edge table is enough: DuckDB pushes each hop's join keys into the next scan as a dynamic filter, and zone maps on the sorted `src` column skip all but a handful of the 562 row groups. For context, the factorized spike's CSR prototype had flat 2-hop and 3-hop p95s of 0.023 and 0.230 ms (8 queries at a time, one thread each): 54× and 19× lower than DuckDB's. M0-42 should tighten the k-hop targets against these numbers; as written they don't distinguish HopGraph from DuckDB.
2. **DuckPGQ is 1.7–3.3× slower than the equivalent SQL** on the same table at every percentile, and 3.3× slower from the top node. Its `MATCH` translation joins the vertex table at every hop, which plain SQL doesn't need. In one unrecorded trial, the 3-hop count from the top node (191,286,208 walks) took 21.8 s in DuckPGQ and 0.22 s as SQL. DuckDB's SQL is the stronger baseline, so it is the one the targets should cite.
3. **Filter + aggregate on Parquet costs about the same at any selectivity on an unsorted column**: 330–370 ms warm, 0.86–0.94 s cold, because every row's `score` is decoded before the filter applies. Statistics are what change that: the `id` range query skips row groups and takes 18 ms. For HopGraph to be within 1.5×, it needs about ≤ 0.5 s warm and ≤ 1.4 s cold on these queries, and row-group pruning on sorted columns.
4. **High-cardinality grouping is the expensive case**: 1.2 s and 1.4 GiB for 1M groups, against about 160 MiB for the other queries.
5. **Loading the edge list takes 1.05 s** (parse 69M edges and sort, 8 threads). It is a reference for HopGraph's ingest rows rather than a target: DuckDB's table has no CSR and no reverse direction.

The harness's `bytes_per_s` and `cycles/byte` for the Parquet scenarios divide by the whole file's size, though DuckDB reads only the columns a query names.
