<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/logo-wordmark-dark.svg">
    <img src="assets/logo-wordmark-light.svg" alt="HopGraph: DuckDB for graphs" width="560">
  </picture>
</p>

<p align="center">
  <strong>An embedded, local-first graph database for data scientists.</strong><br>
  Point it at the files you already have. Query, analyze, and explore billion-edge graphs on a laptop.
</p>

<p align="center">
  <a href="https://github.com/jasonsgraham/hopgraph/milestone/1"><img alt="Status: design phase" src="https://img.shields.io/badge/status-design%20phase-7c3aed"></a>
  <a href="https://github.com/jasonsgraham/hopgraph/issues/35"><img alt="Milestone: M0 Foundations" src="https://img.shields.io/badge/milestone-M0%20Foundations-0e7490"></a>
  <img alt="Core: Rust" src="https://img.shields.io/badge/core-Rust-f59e0b">
  <img alt="API: Python first" src="https://img.shields.io/badge/API-Python%20first-1e1b4b">
  <a href="LICENSE"><img alt="License: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-0e8a16"></a>
</p>

---

> [!NOTE]
> **HopGraph is in the design phase. There is no code yet.** Everything below describes the planned 0.1 release. Work is tracked in the [M0 milestone](https://github.com/jasonsgraham/hopgraph/milestone/1); the design lives in this repository's docs.

## Why HopGraph

Graph tools make data scientists pay five taxes before they learn anything. HopGraph removes them:

| Tax | Today | HopGraph |
| :--- | :--- | :--- |
| **Setup** | Declare a schema, run a server, write a conversion script | `hopgraph edges.csv` and you're querying |
| **Ingest** | Slow, RAM-hungry imports | One streaming pass under a memory limit; columnar data left in place |
| **Workstation** | The whole graph must fit in RAM | Compressed, paged storage: the graph only has to fit on disk |
| **Impedance** | Custom result formats | Arrow results, zero-copy into Polars, pandas, NumPy, DuckDB, PyTorch |
| **Blindfold** | No way to see inside | A web explorer built into the same binary |

The reference target is a **16 GB, 8-core laptop** running **1B+ edge graphs** such as Twitter-2010, com-Friendster, and ogbn-papers100M.

## What it will look like

_Planned API, subject to change during M0–M4._

```python
import hopgraph

# Any plain-text graph in, no script: the sniffer figures out the layout
db = hopgraph.read_graph("soc-LiveJournal1.txt.gz", directed=True)

# Cypher, with zero-copy results
top = db.query("""
    MATCH (a)-->(b)
    RETURN b.id AS user, count(*) AS followers
    ORDER BY followers DESC LIMIT 10
""").pl()

# Algorithms run in the engine, without copying the graph
g = db.graph()
ranks = g.algo.pagerank().stream()            # Arrow / Polars
g.algo.louvain().mutate("community")          # session column for the explorer

db.save("livejournal.hop")                    # keep it: reopens in under a second
db.ui()                                       # explore it in the browser
```

```console
$ hopgraph edges.csv                                    # sniff, ingest, open the REPL
$ hopgraph graph.hop -c "MATCH (n) RETURN count(n)" -json
$ hopgraph ui graph.hop                                 # the web explorer
```

## Planned for 0.1

- **Ingest anything plain**: CSV/TSV/whitespace edge lists, adjacency lists, node/edge/feature tables in any combination, JSON Lines, Parquet, Arrow, NumPy `.npy`/`.npz`, local or remote (HTTP, S3, GCS, Azure, Hugging Face). Directed and undirected graphs are both first class.
- **Laptop scale**: Memory-mapped, compressed CSR storage per relationship type; an explicit `memory_limit`; out-of-core ingest and spilling.
- **Cypher**: A DuckDB-style vectorized, morsel-parallel engine with factorized results and worst-case optimal joins; `LOAD FROM` files and DataFrames; `COPY … TO` Parquet.
- **Graph analytics**: A GDS-class algorithm catalog (centrality, community, paths, similarity, link prediction, FastRP) with `stream` / `stats` / `mutate` / `write` / `estimate` modes, and projections that are views rather than copies.
- **Graph ML**: Samplers, edge splits, and a PyTorch Geometric `FeatureStore` / `GraphStore` backend for out-of-core GNN training.
- **Web explorer**: Served in-process on localhost: overview, search, expansion, coarsened community views, color by algorithm results.

Transactional writes, constraints, indexes, and format stability arrive in **1.0**. Knowledge-graph and GraphRAG features, time travel, more formats, and WASM come after.

## Performance targets

Design targets on a 16 GB laptop, calibrated in M0 against measured baselines (full table and basis in [PLAN.md](PLAN.md#performance-targets)).

| Scenario | Target |
| :--- | :--- |
| Ingest Twitter-2010 (1.47B edges) from a text edge list | ≤ 10 min, peak RSS ≤ 12 GiB |
| Reopen any bundle to first query | < 1 s |
| 2-hop count on soc-LiveJournal1 | p95 no slower than LadybugDB |
| PageRank, 20 iterations, Twitter-2010 on 16 GB | ≤ 45 s |
| Core algorithms on in-RAM graphs | No slower than NetworKit; within 1.5× of GAPBS |
| Filter + aggregate on attached Parquet | Within 1.5× of DuckDB |
| `pip install` to PageRank in the explorer | < 5 min |

## Documentation

| Document | What's in it |
| :--- | :--- |
| [DESIGN.md](DESIGN.md) | Product design: users, goals, requirements, decisions, competitive position |
| [architecture.md](architecture.md) | Technical design: storage, ingest, query engine, analytics, transactions, interfaces, explorer |
| [PLAN.md](PLAN.md) | Milestones M0–M7, post-1.0 tracks, performance targets, risks |
| [M0-TASKS.md](M0-TASKS.md) | The M0 task list: owners, order, conventions |
| [M1-TASKS.md](M1-TASKS.md) | The M1 task list: owners, order, coverage |
| [CONCEPTS.md](CONCEPTS.md) | Glossary |

## Contributing

M1 builds ingest and the topology: any supported edge input into a bundle that opens instantly, under bounded memory. M0's foundations (the benchmark harness, baselines, reference specs, and decisions) are in place.

1. Start from the [M1 tracking issue](https://github.com/jasonsgraham/hopgraph/issues/101). Each task is an issue labeled by `owner:` role, `wave:`, `size:`, and `kind:`.
2. Pick an issue whose **blocked by** list is clear. Dependencies are native GitHub issue links and are also listed in each issue body.
3. Follow the conventions in [M0-TASKS.md](M0-TASKS.md#conventions-set-by-m0-01) and [M1-TASKS.md](M1-TASKS.md#conventions). Production code goes in `crates/`, prototypes in `spikes/`, decisions are recorded in `decisions/`, and benchmark results come from the harness.

## License

[Apache-2.0](LICENSE). See [NOTICE](NOTICE) and [decision record 0001](decisions/0001-license.md).
