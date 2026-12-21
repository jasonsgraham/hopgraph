# Baselines (M0-30 to M0-34)

[#23](https://github.com/jasonsgraham/hopgraph/issues/23), [#22](https://github.com/jasonsgraham/hopgraph/issues/22), [#24](https://github.com/jasonsgraham/hopgraph/issues/24), [#25](https://github.com/jasonsgraham/hopgraph/issues/25), [#26](https://github.com/jasonsgraham/hopgraph/issues/26). This directory holds the measurements that PLAN.md's targets compare against: NetworKit, GAPBS, and igraph for algorithms (M0-31), DuckDB and DuckPGQ for property scans and k-hop queries ([below](#duckdb-and-duckpgq-m0-30)), Neo4j GDS end to end ([below](#neo4j-gds-community-edition-m0-32)), Kùzu and LadybugDB for ingest, pattern queries, and writes ([below](#kùzu-0113-and-ladybugdb-m0-33)), and PyG for GNN neighborhood sampling ([below](#pyg-neighborloader-m0-34)); the Cypher oracles are in [`../oracles/`](../oracles/README.md). Each is a harness scenario, `bench/scenarios/<system>-<algorithm>-<dataset>.toml` (suite `baselines`). A HopGraph scenario named `hopgraph-<algorithm>-<dataset>` is compared with them through `baseline_system` checks in [`targets.toml`](../targets.toml).

| System | Version | How it runs |
| :--- | :--- | :--- |
| NetworKit | 11.3 | [`networkit_run.py`](networkit_run.py) under `bench/.venv`, 8 threads |
| igraph | 1.0.0 (python-igraph) | [`igraph_run.py`](igraph_run.py) under `bench/.venv`; igraph is single-threaded |
| GAPBS | master `941462c` (2026-10-13) | [`build-gapbs`](build-gapbs) builds it with OpenMP and GAPBS's own flags (`-O3`); `OMP_NUM_THREADS=8` |
| DuckDB | 2.0.1 | [`duckdb_run.py`](duckdb_run.py) under `bench/.venv`, 8 threads |
| DuckPGQ | community build `7e300af593` for DuckDB 2.0.1 | the same runner; installed into `bench/.venv/duckdb-extensions` on first use, version checked on every run |
| Neo4j + GDS | Community Edition 2026.11.0 + GDS 2026.11.0, Java 21 | [`install-neo4j`](install-neo4j) installs both (SHA-256 pinned); [`gds_run.py`](gds_run.py) under `bench/.venv` with the Neo4j 6.4.1 driver; concurrency 4, the Community Edition cap |
| Kùzu, LadybugDB | 0.11.3 (the final release); 0.24.0 (pip `ladybug`, 2026-12-20) | [`kuzu_run.py`](kuzu_run.py) under `bench/.venv`, 8 threads, default buffer pool (80% of RAM); one engine per process, as their Python modules can't share one |
| PyG | torch 2.15.0 (CPU), torch_geometric 2.8.1, pyg-lib 0.10.0 (the newest pyg-lib wheels are for torch 2.15) | [`pyg_run.py`](pyg_run.py) under `bench/.venv` with [`requirements-pyg.txt`](requirements-pyg.txt); input built once by [`pyg_prepare.py`](pyg_prepare.py) |

```console
$ python3 -m venv bench/.venv && bench/.venv/bin/pip install --require-hashes -r bench/baselines/requirements.txt
$ bench/baselines/build-gapbs                    # macOS: brew install libomp
$ bench/baselines/install-neo4j                  # Neo4j + GDS; needs Java 21 or 25 (JAVA_HOME, or /usr/libexec/java_home -v 21)
$ bench/.venv/bin/pip install --require-hashes -r bench/baselines/requirements-pyg.txt   # PyTorch + PyG, for M0-34
$ bench/.venv/bin/python bench/baselines/pyg_prepare.py    # ogbn-products/pyg, the PyG baseline's input
$ bench/datasets/fetch soc-LiveJournal1 com-Orkut twitter-2010 com-Friendster synthetic-nodes-100M ogbn-products ldbc-snb-sf1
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

## Neo4j GDS Community Edition (M0-32)

`gds-<algorithm>-soc-LiveJournal1` runs the whole workflow a GDS user runs on an edge list, in a fresh database per repetition, and times each step:

1. **Import** (`import_s`): write a node file of ids 0 .. 4,847,570, then `neo4j-admin database import full` of it and the `.el` edge list (tab-delimited, integer ids). This is Neo4j's bulk path, much faster than `LOAD CSV`.
2. **Start** (`start_s`): `neo4j console` until it answers a query. Heap 8 GiB (initial = max), page cache 3 GiB, which holds the whole 1.9 GB store.
3. **Project** (`project_s`): `gds.graph.project`. Natural orientation for PageRank and WCC; undirected with parallel relationships merged for Louvain, as NetworKit's Louvain gets the simple undirected graph.
4. **Run** (`kernel_s`): the algorithm in `stats` mode at concurrency 4, the Community Edition cap, recorded with every result (`concurrency`, and the scenario's `threads = 4`). PageRank: 20 iterations, tolerance 0, damping 0.85, as NetworKit.

`e2e_s` is the sum of the four, and it is what the "End-to-end load + project + run … faster than GDS Community Edition from the same edge list" target compares with HopGraph's `e2e_s`. The harness's `wall_s` adds about 11 s of Python start-up and server shutdown. `ref-mac`, recorded 2026-12-20, 3 repetitions, warm; medians.

| Algorithm | Import | Start | Project | Run | **End to end** | Peak memory | Result |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | :--- |
| PageRank | 34.6 s | 7.7 s | 4.3 s | 6.7 s | **53.2 s** | 7.5 GiB | 20 iterations |
| WCC | 33.8 s | 7.9 s | 4.3 s | 0.65 s | **46.7 s** | 6.1 GiB | 1,876 components |
| Louvain | 34.3 s | 7.6 s | 6.8 s | 65.5 s | **115.7 s** | 10.3 GiB | 3,891–4,022 communities, modularity 0.75, 4 levels |

The same algorithms in the in-memory baselines on the same machine (load = reading the text edge list; run = the algorithm alone):

| Algorithm | GDS: load (import + start + project) / run | NetworKit 11.3, 8 threads: load / run | GAPBS, 8 threads: run |
| :--- | ---: | ---: | ---: |
| PageRank | 46.5 s / 6.7 s | 9.4 s / 2.9 s | 0.38 s |
| WCC | 45.9 s / 0.65 s | 9.4 s / 0.98 s | 0.028 s |
| Louvain | 48.7 s / 65.5 s | 11.2 s / 11.6 s | — |

### Findings

1. **Getting the graph into GDS costs 46–49 s before any algorithm runs**: import 34 s, server start 8 s, projection 4–7 s. That is 5× NetworKit's text loading, and 88% (PageRank) and 98% (WCC) of the end-to-end time. "Faster than GDS end to end" is therefore a loose bar: HopGraph's ingest plus algorithm has 47–116 s. M0-42 should decide whether the target stays "faster" or becomes a ratio.
2. **At its 4-core cap, GDS runs PageRank 2.3× and Louvain 5.6× slower than NetworKit on 8 threads**. WCC is the exception: 0.65 s against NetworKit's 0.98 s. GAPBS is 18× (PageRank) and 23× (WCC) faster than GDS.
3. **Memory is the configuration, not the graph**: 6.1–10.3 GiB at peak, set by the 8 GiB heap and 3 GiB page cache (plus the importer's off-heap buffers), against NetworKit's 1.7–2.7 GiB. On a 16 GB machine those settings leave little for anything else, and a user who doesn't size the heap per graph pays for them on every run.
4. **GDS's Louvain is not deterministic at concurrency 4**: 3,891, 3,942, and 4,022 communities in the three repetitions. As PLAN.md says for acceptance, community results are compared by modularity (0.75), not by labels.

## Kùzu 0.11.3 and LadybugDB (M0-33)

`kuzu-*` and `ladybug-*` scenarios on `ref-mac`, recorded 2026-12-20; medians of 3 repetitions unless noted. The Cypher oracle set and its findings are in [`../oracles/`](../oracles/README.md).

**Ingest.** `COPY` from the edge list (`*-ingest-soc-LiveJournal1`). The schema DDL (`CREATE NODE TABLE N(id INT64, PRIMARY KEY(id))`, `CREATE REL TABLE R(FROM N TO N)`) is untimed, as the target says. The timed part writes a node-id file, runs `COPY N`, then runs `COPY R` from the `.el` file (`kernel_s`). The "Ingest vs. Kùzu" target checks HopGraph against both engines, cold.

| | Kùzu, cold / warm | LadybugDB, cold / warm |
| :--- | ---: | ---: |
| soc-LiveJournal1 (69M edges) | 29.2 s / 29.6 s | 84.2 s / 80.1 s |
| Database on disk | 2.96 GB | 1.25 GB |
| Peak memory | 4.2 GiB | 4.7 GiB |
| Twitter-2010 (1.47B edges), cold, default settings | `memory_limit` after 80 s | `memory_limit` after 229 s |

On Twitter-2010, both engines' default buffer pool (80% of 16 GB) pushed the process past the 14 GiB limit, the same budget NetworKit's Twitter run gets. That is the recorded result. An unrecorded trial with an 8 GiB buffer pool kept Kùzu under the limit, but its spill file grew past the 53 GB of free disk. So on this machine neither engine ingests Twitter-2010. The Twitter comparison waits for the 64 GB secondary machine (#6).

**Pattern queries on soc-LiveJournal1** use the same 1,000 median-degree seeds and top node as the DuckDB baseline, one query at a time on 8 threads, after a `COPY` (`load_s`). Both engines return the DuckDB totals exactly, so their fixed-length patterns count walks.

| p50 / p95 / p99 | Kùzu | LadybugDB | DuckDB (above) |
| :--- | ---: | ---: | ---: |
| 1-hop | 1.26 / 1.50 / 1.66 ms | 0.11 / 0.14 / 0.16 ms | p95 0.72 ms |
| 2-hop | 1.84 / 2.29 / 2.53 ms | 0.13 / 0.16 / 0.18 ms | p95 1.25 ms |
| 3-hop | 4.95 / 12.5 / 21.1 ms | 0.19 / 0.32 / 0.56 ms | p95 4.47 ms |
| 2-hop from the top node | 28.5 ms | 2.5 ms | 11.2 ms |
| 3-cycles through a seed (`(a)->(b)->(c)->(a)`) | 5.8 / 15.4 / 22.3 ms | 0.29 / 0.36 / 0.40 ms | — |
| Whole-graph 3-cycle count (1 repetition) | 226 s | 214 s | — |

The whole-graph `MATCH (a)-[:R]->(b)-[:R]->(c)-[:R]->(a) RETURN count(*)` returns 730,982,880 in both engines: each directed 3-cycle counted once per rotation. GAPBS counts LiveJournal's 285,730,264 undirected triangles in 1.2 s and NetworKit in 3.8 s, so a Cypher triangle count through `MATCH` takes about 180× as long as GAPBS and 57× as long as NetworKit, in either engine.

**Write path** (`*-merge-soc-LiveJournal1`): `UNWIND $rows AS r MERGE (a:N {id: r.s}) MERGE (b:N {id: r.d}) MERGE (a)-[:R]->(b)` over the first 1M soc-LiveJournal1 edges, in 10,000-row batches, into an empty database with `id` as the primary key. Then the same batches run again, when everything exists.

| | Kùzu | LadybugDB |
| :--- | ---: | ---: |
| First pass (creates) | 8,633 rows/s; batch p50 / p95 1,224 / 1,347 ms | 105,938 rows/s; 77 / 241 ms |
| Second pass (matches) | 7,742 rows/s; 1,289 / 1,311 ms | 162,741 rows/s; 55 / 98 ms |
| Relationships afterwards (1,000,000 distinct pairs) | **1,062,459** | 1,000,000 |

### Findings

1. **LadybugDB answers pattern queries 10–43× faster than Kùzu and 4–14× faster than DuckDB**: 2-hop p95 0.16 ms and 3-hop p95 0.32 ms. These are the numbers HopGraph's k-hop targets should be set against in M0-42. PLAN's 1 / 20 / 100 ms are 7× to 310× looser than LadybugDB's p95s, so they don't decide anything. LadybugDB still trails the factorized spike's CSR prototype at 3 hops: 0.32 ms against 0.035 ms factorized and 0.230 ms flat.
2. **Kùzu ingests 2.8× faster than LadybugDB** (29 s against 82 s on LiveJournal), but writes a 2.4× larger database. LadybugDB's `COPY` is system-time bound: an unrecorded `time` showed 80 s user and 212 s system for 77 s of wall time. "Faster than Kùzu and LadybugDB" therefore means beating Kùzu's 29 s on LiveJournal.
3. **Neither engine ingests Twitter-2010 on 16 GB at default settings** (above). This is the laptop-scale gap DESIGN.md's position rests on, now measured.
4. **Kùzu 0.11.3's `MERGE` is incorrect: it duplicates relationships.** The second pass over existing data created 62,459 extra relationships in every repetition (4,170 duplicated pairs in a 100k-row trial), even with one-row batches. LadybugDB 0.24.0 leaves exactly 1,000,000. Kùzu's `MERGE` is also 12–21× slower, so the M7 write-path target should be set against LadybugDB: about 106k rows/s creating and 163k rows/s matching.
5. **Whole-graph cyclic patterns cost minutes in both engines** (214–226 s), about 180× GAPBS's triangle count. PLAN's "triangle count through `MATCH` within 2× of the algorithm" target asks for something neither engine comes close to, and that is where factorized intersection (architecture §3.7) has to earn its place.
6. **Kùzu also gives wrong answers on two of the 33 oracle queries** (grouped `count(DISTINCT …)` followed by other aggregates); LadybugDB matches all 33 ([oracles](../oracles/README.md)).

## PyG NeighborLoader (M0-34)

`pyg-neighborloader-ogbn-products` is the reference for "GNN neighborhood sampling … ≥ 50% of PyG's in-memory sampler throughput on ogbn-products", which compares `reported.seeds_per_s`.

**Input.** [`pyg_prepare.py`](pyg_prepare.py) reads OGB's raw CSVs (`ogbn-products/ogb`, pinned) with DuckDB and writes `ogbn-products/pyg/`, a harness artifact whose identity is `manifest.json`. It holds:

- the symmetric graph as CSR: 2,449,029 nodes and 123,718,280 directed edges, as PyG's own ogbn-products loader symmetrizes it;
- float32 features (100 per node), labels, and the sales-ranking train split.

Each run loads these arrays and builds a `Data` object (`load_s`).

**What runs.** Each run makes two passes, each one epoch over the 196,615 training nodes, shuffled with seed 42. Both use fan-out [15, 10, 5], batch size 1,024 (193 batches), and `num_workers = 0`, the default; torch runs on 8 threads.

1. **The full loader** (`kernel_s`, `seeds_per_s`, …): sampling plus gathering each batch's features and labels, as training sees it.
2. **Sampling alone** (`sample_*`): the same graph without node data.

The runner fails unless pyg-lib is in use, because without it `NeighborLoader` falls back to a slower path. Every repetition samples the same 78,589,548 nodes and 137,372,430 edges.

`ref-mac`, recorded 2026-12-21, 3 repetitions, warm; medians.

| | Full loader (features included) | Sampling only |
| :--- | ---: | ---: |
| **Training nodes (seeds) per second** | **10,387** | 12,956 |
| Sampled nodes per second | 4.15M | 5.18M |
| Sampled edges per second | 7.26M | 9.05M |
| Epoch | 18.9 s | 15.2 s |
| Batch p50 / p95 | 94 / 104 ms | 77 / 81 ms |
| Load (arrays, `Data`, loaders) | 14.8 s | |
| Peak memory | 9.5 GiB | |

### Findings

1. **HopGraph's sampling target is ≥ 5,193 seeds/s**: half of PyG's 10,387, on ogbn-papers100M within `memory_limit`. Papers100M has 45× more nodes than products, and its 57 GB of features don't fit in 16 GB. So the target asks for half of an in-memory sampler's throughput from data that mostly lives on disk.
2. **Sampling is 80% of PyG's epoch**: 15.2 s of 18.9 s, and pyg-lib samples on one thread (an unrecorded `time` showed user time about equal to wall time). Gathering features (78.6M rows of 100 float32 per epoch, about 31 GB copied) adds 25%. A backend that samples in parallel can beat PyG's in-memory number even with slower feature access.
3. **PyG's in-memory approach needs 9.5 GiB for 2 GB of arrays**: int64 `edge_index`, the CSC copy `NeighborLoader` builds, and the features. This is why papers100M can't use it on 16 GB, and why the target is relative to products rather than papers100M.
