# HopGraph Design

## Overview

HopGraph is an embedded, local-first analytical graph database: **DuckDB for graphs**. A data scientist points it at the files they already have, locally or at a URL (CSV, edge lists, adjacency lists, node/edge/feature tables, Parquet, NumPy). Within minutes they can query, run algorithms on, train GNNs over, and visually explore graphs with billions of edges on a laptop.

It removes five costs that today's tools impose:

1. **The Setup Tax**: Most graph tools need a schema, a server, or a conversion script before the first query. HopGraph turns `hopgraph edges.csv` or `hopgraph.read_graph("edges.csv")` into a queryable graph in one step, as DuckDB does for tables.
2. **The Ingest Tax**: Large graphs mean slow, RAM-hungry imports. HopGraph sniffs the files, builds the graph in one streaming pass with bounded memory, and leaves columnar property data in place.
3. **The Workstation Tax**: In-memory graph libraries (NetworkX, igraph, graph-tool, NetworKit) need the whole graph, usually as heavy objects, in RAM. HopGraph's storage is compact and paged from disk, so the graph only has to fit on disk, not in RAM.
4. **The Impedance Mismatch**: Graph results usually come back in a custom format. HopGraph returns Arrow data that Polars, pandas, NumPy, SciPy, DuckDB, and PyTorch use without a copy.
5. **The Blindfold**: Local databases are hard to see into. HopGraph ships a native web explorer in the same binary.

This document is the product-level design: who HopGraph is for, what it must do, and the decisions that shape it. [architecture.md](architecture.md) is the detailed technical design, [PLAN.md](PLAN.md) is the build sequence, and [CONCEPTS.md](CONCEPTS.md) defines the vocabulary.

## Target User and Workflows

**Primary user**: a data scientist or analyst working in Python/Jupyter on a laptop, with no database administrator and no cluster.

**Reference machine**: 16 GB RAM, 8 cores, NVMe SSD. **Reference scale**: graphs with 1B+ edges (e.g. Twitter-2010, com-Friendster, ogbn-papers100M), plus node and edge features.

**Core workflow**

```mermaid
flowchart LR
  F[Files or URLs: CSV, edge list, adjacency list, Parquet, NumPy, features] --> S[Sniff + review spec]
  S --> T[Temporary database]
  S --> I[.hop bundle]
  T -->|save| I
  I --> E[Explore in web UI]
  I --> Q[Query: Cypher / Python]
  I --> A[Algorithms]
  I --> G[GNN training via PyG]
  Q --> X[Polars / pandas / NumPy / DuckDB / PyTorch]
  A --> X
  A --> E
```

**Secondary workloads (after 1.0)**: knowledge-graph construction and enrichment, GraphRAG (vector + graph), entity resolution, and RDF/SKOS interchange. The architecture accommodates them (multi-label catalog, typed edge properties, `MERGE`, secondary indexes), but they don't drive the first releases.

## Goals

| ID | Goal |
| :--- | :--- |
| G1 | **Any plain-text graph in, without a script**: delimited text (CSV, TSV, whitespace, custom delimiters), JSON Lines, edge lists, adjacency lists, and node/edge/feature tables in any combination; also Parquet, Arrow IPC, NumPy `.npy`/`.npz`, Kùzu exports, and remote URLs |
| G2 | **Very large graphs on a laptop**: ingest, query, run algorithms on, and train GNNs over 1B+ edge graphs within the reference machine's 16 GB, under an explicit memory limit |
| G3 | **DuckDB-class speed**: vectorized, factorized, morsel-parallel execution that saturates every core; property scans competitive with DuckDB; algorithms close to NetworKit and GAPBS on graphs that fit in RAM, and still running on graphs that don't |
| G4 | **Instant reopen**: an ingested bundle opens in under a second, with no reload |
| G5 | **Data-science native**: Python-first API; zero-copy results into Polars, pandas, NumPy, SciPy sparse, DuckDB, and PyTorch / PyG, including out-of-core GNN training |
| G6 | **Native web explorer**: browse, search, expand, query, and color by algorithm results in a browser, served by the same process |
| G7 | **Lean**: one engine, one self-contained binary/wheel, minimal dependencies, no server to run, no configuration needed |
| G8 | **Directed and undirected graphs** as first-class citizens in storage, queries, algorithms, and export |
| G9 | **DuckDB-grade local developer experience**: query files in one call, a polished CLI and REPL, settings, actionable errors, and data portable across versions (see [Local Developer Experience](#local-developer-experience)) |

## Non-Goals

- Distributed or clustered execution. HopGraph scales up within one machine, not out.
- Many concurrent writers or OLTP-server workloads. There is one writer and many readers (see Key Decisions).
- A general SQL engine. DuckDB already exists; HopGraph interoperates through Arrow.
- ML training pipelines and a model catalog, as in Neo4j GDS, and clustering on feature vectors (K-means, HDBSCAN). Training stays in scikit-learn and PyG; HopGraph supplies features, embeddings, splits, and samples.
- Attaching other databases (Postgres, SQLite, DuckDB files) as live sources. Their data arrives through Arrow (Python) or files.
- An RDF triplestore. RDF is an import format (post-1.0 knowledge-graph track).
- Rendering billion-element graphs as node-link diagrams. The UI renders bounded subgraphs plus aggregate views.
- Running the main engine inside the browser. A WASM build is a separate, later target for small graphs.

## Requirements

### Ingest (architecture §2)

- **Roles**: `nodes`, `edges`, `node_features`, `edge_features`, `adjacency`, and `mixed` (nodes and edges in one file), in any combination. Examples: edges only; nodes + edges; edges with inline properties; nodes with inline features; separate feature files keyed by ID or aligned by row position; NumPy `edge_index` arrays.
- **Containers**: delimited text with any single-byte or whitespace delimiter, JSON Lines, Parquet, Arrow IPC/Feather, NumPy `.npy`/`.npz`, and in-memory Arrow, Polars, pandas, NumPy, or DuckDB results (via Arrow). gzip and zstd decompression is transparent. Globs and directories of same-role files are accepted.
- **Remote inputs**: `http(s)`, S3, GCS, Azure, and Hugging Face URLs, imported into the bundle.
- **Graph text layouts**: plain edge lists (two or more columns, optional header, `#`/`%` comment lines, e.g. SNAP `.txt`), and adjacency lists (a node followed by its neighbors on each line).
- **Heterogeneous IDs**: per-file ID namespaces, so different node types can reuse the same IDs (`Paper 0`, `Author 0`).
- **Directedness**: declared per relationship type at ingest (`directed` is the default). Undirected types store each edge once. Ingest reports reciprocity so users can spot edge lists that are symmetric but labeled as directed.
- **Auto-detection**: a sniffer proposes the full ingest spec (dialect, header, types, roles, column mapping), and the user can review and override it before anything is built.
- **Append**: more files can be ingested into an existing bundle (0.1).
- **Migration**: a Kùzu/LadybugDB `EXPORT DATABASE` directory is accepted as input.
- **Bounded memory**: ingest never needs more than the memory limit, whatever the input size.
- **Errors**: line-numbered diagnostics; policy `fail` (default) or `skip` with a rejects file.
- **Reproducibility**: every ingest spec is stored in the bundle, so the bundle can be rebuilt from its sources.

### Query (architecture §2.8, §3)

- Cypher (0.1): `MATCH`, `OPTIONAL MATCH`, `WHERE`, `WITH`, `RETURN`, `ORDER BY`, `SKIP`, `LIMIT`, aggregation, `UNWIND`, `UNION`, `CALL`, `EXISTS` subqueries, `CASE`, shortest paths, variable-length and undirected patterns, and a math/string/list/temporal function library.
- File access from Cypher: `LOAD FROM` scans files, URLs, and DataFrames as rows; `COPY … TO` writes results to CSV, Parquet, or JSON Lines.
- Writes (`CREATE`, `MERGE`, `SET`, `DELETE`) from 1.0.
- Schema introspection: `db.schema.*` procedures and the Python `db.schema` object.
- A fluent Python traversal API that compiles to the same plans as Cypher.

### Analytics (architecture §4)

- Statistics: degree distributions, counts per label/type, reciprocity, component sizes, clustering coefficient, assortativity, diameter and effective diameter, partition quality (modularity, conductance).
- Traversal and paths: BFS / k-hop, DFS, unweighted, weighted, and negative-weight shortest paths, A*, k shortest paths, topological sort, DAG longest path, minimum spanning forest.
- Centrality: degree, PageRank (including personalized), ArticleRank, eigenvector, Katz, HITS, betweenness, closeness, and harmonic (exact on small graphs, sampled with error guarantees on large ones), bridges, articulation points.
- Community and structure: WCC, SCC, label propagation, Louvain/Leiden (seedable for incremental reruns), k-core, triangle count and listing, small-clique counting, clustering coefficient, cycle detection.
- Similarity and link prediction: Jaccard and Overlap on neighborhoods; cosine, Pearson, and Euclidean on features; approximate KNN graphs; topological link-prediction scores; leakage-safe edge splits.
- Embeddings and ML support: FastRP; sampling (node, edge, neighborhood, random walk with restart), induced and ego subgraphs, random walks, and a PyG `FeatureStore`/`GraphStore` backend for out-of-core training.
- Projections: label/type selection, node and edge filters, orientation, parallel-edge aggregation, derived relationship types, and named projections, all as views rather than copies.
- Modes: `stream` (Arrow), `stats` (summary), `mutate` (session column), `write` (persisted; a generation write in 0.1, also transactional from 1.0), and `estimate` (memory check before running).
- Custom algorithms from Python through a parallel neighborhood-aggregation primitive; synthetic graph generators.

### Interfaces (architecture §6, §7)

- Python package `hopgraph` (one wheel that also carries the CLI and web UI), including a module-level default connection (`hopgraph.query`) and `hopgraph.read_graph`.
- CLI `hopgraph`: a REPL with completion and highlighting; one-shot `-c` and stdin scripts; `sniff`, `ingest`, `stats`, `ui`, `export`, `dump`/`restore`/`rebuild`, `refresh`, `materialize`, `datasets`, `generate`, `verify`.
- Settings (`memory_limit`, `threads`, `temp_directory`, `io_mode`, and more) through Python, Cypher, CLI flags, or environment variables.
- Web explorer started by `hopgraph ui` or `db.ui()`, including inline in Jupyter.
- Exports: CSV, Parquet, GEXF, and GraphML files; Cypher `COPY … TO`; SciPy CSR, PyG/DGL tensors, and NetworkX (bounded size) objects; whole-database dumps.
- Built-in demo and benchmark datasets (`hopgraph.datasets`).

### Non-Functional

| Area | Requirement |
| :--- | :--- |
| Platforms | Linux, macOS, Windows on x86-64 and arm64 |
| Memory | Peak process memory stays within `memory_limit` (default 75% of RAM) plus OS-managed mapped pages |
| Reopen | Bundle opens and answers its first query in under 1 s cold |
| Durability | Generation writes (ingest, append, `write`, `materialize`) are crash-safe through an atomic generation switch; committed transactional writes (1.0) are durable through WAL `fsync` |
| Footprint | CLI binary including web assets under 50 MB |
| Time to first insight | From `pip install hopgraph` to PageRank on a downloaded edge list, colored in the explorer, in under 5 minutes (excluding download time) |
| Usability | Zero-config defaults, progress reporting and cancellation for long operations, actionable errors that name the fix |
| Distribution | PyPI wheel; standalone CLI through GitHub releases, Homebrew, winget, and an install script |

Initial performance targets on the reference machine are in [PLAN.md](PLAN.md#performance-targets). The benchmark harness calibrates them in M0.

## Local Developer Experience

DuckDB sets the bar for local data tools. Each of its defining traits maps to a HopGraph requirement:

| DuckDB experience | HopGraph equivalent | Milestone |
| :--- | :--- | :--- |
| `pip install duckdb`; a single binary with no dependencies | One wheel with library, CLI, and web assets; standalone CLI binary | M4 |
| `SELECT * FROM 'file.csv'` with automatic CSV sniffing | `hopgraph edges.csv`, `hopgraph.read_graph(…)`, Cypher `LOAD FROM`; a graph-aware sniffer (roles, layouts, directedness hints) | M1–M4 |
| Querying DataFrames by variable name | `LOAD FROM df` / `LOAD FROM $df`; ingest from frames | M3, M4 |
| `:memory:` databases and `duckdb.sql()` | Temporary databases; `hopgraph.query()`; `db.save()` | M1, M4 |
| httpfs (HTTP, S3, Hugging Face) | Remote URLs for ingest and `LOAD FROM` | M2, M3 |
| CLI with highlighting, completion, `.mode`, `.timer`, `-c`, `-csv`/`-json` | The same REPL and invocation feature set | M3 |
| `DESCRIBE`, `SUMMARIZE` | `.schema`, `db.schema`, `CALL db.schema.*`, `hopgraph stats` | M1–M4 |
| `EXPLAIN ANALYZE`, progress bar | `PROFILE`; progress bars in Python, CLI, and the explorer | M3, M4, M6 |
| `SET memory_limit / threads / temp_directory`; larger-than-memory spilling | Settings (architecture §6.5); spilling under `memory_limit` | M1, M3 |
| `COPY … TO`, `EXPORT DATABASE` | `COPY … TO`; `dump` / `restore` / `rebuild` | M3, M4 |
| Storage format stable from 1.0 | Format freeze at 1.0; `migrate` afterwards | M7 |
| Extensions with install, load, autoload | Extension ABI designed in M0; built-ins in 0.1; loadable extensions post-1.0 | M0, T7 |
| Local UI (`duckdb -ui`) | Built-in, offline web explorer | M6 |
| One read-write process or many read-only | Same, plus an in-process explorer and lock errors that name the holder | M1, M6 |
| "Did you mean …" errors | Nearest-name suggestions; line-numbered ingest errors | M1, M3 |
| Clients for many languages | Python, CLI, and C ABI in 0.1; R, Julia, Node post-1.0 | T6 |
| WASM shell | Small-graph WASM build | T4 |

## Architecture Summary

| Layer | Design | Details |
| :--- | :--- | :--- |
| Ingest | Sniffer → ingest spec → parallel parse → ID resolution → out-of-core CSR build → generation commit; append ingest; remote and Kùzu-export inputs | architecture §2 |
| Topology | Static CSR partitioned by relationship type and direction (symmetric partition for undirected types), compressed; in-memory Delta Tier for writes | architecture §1.1 |
| I/O | mmap by default; buffered `pread` mode for larger-than-RAM random access; explicit memory limit with spilling | architecture §1.3 |
| IDs | Dense physical IDs in per-namespace ranges; identity mapping for dense integer IDs, persisted on-disk index otherwise; no reuse between compactions | architecture §1.2 |
| Properties | Arrow columns aligned to physical IDs and scoped to label/type ID ranges; native (Arrow IPC in the bundle) or virtual (attached Parquet/Arrow/NumPy); rich types including dictionary-encoded strings and feature columns | architecture §1.4 |
| Catalog | Labels (Roaring bitsets), namespaces, relationship types with directedness and endpoint labels, inferred property types, statistics | architecture §1.5 |
| Execution | Push-based, morsel-driven, vectorized; factorized intermediate results; multiway intersection for cyclic patterns; cost-based entry-point selection; degree-aware work splitting | architecture §3 |
| Algorithms | Run in-engine on the CSR of a snapshot, with projections as views (no copy); GDS-style modes and memory estimation; decoded cache and ingest-time reordering for in-RAM speed; PyG remote backend for GNN training | architecture §4 |
| Transactions | Generation writes from 0.1; single-writer CSN-based MVCC with WAL from 1.0 | architecture §1.0, §5 |
| Interfaces | Rust core behind a C ABI; Python via ctypes + Arrow; CLI and REPL; settings; extensions; dump/restore | architecture §6 |
| Web explorer | In-process HTTP server (localhost, token, read-only by default) + embedded TypeScript/WebGL app | architecture §7 |

## Key Decisions

| Decision | Choice | Rationale |
| :--- | :--- | :--- |
| Primary workload | Data-science graph analytics; KG/GraphRAG after 1.0 | Matches the target user; KG features reuse the same core |
| Starting point | Greenfield | No existing implementation to migrate |
| Core language | Rust (stable toolchain) | Mature Arrow/Parquet crates, memory safety for mmap-heavy code, C ABI and WASM targets |
| SIMD | `std::arch` intrinsics with runtime CPU-feature dispatch (AVX2, AVX-512, NEON) plus autovectorization | Works on stable Rust; one binary for all CPUs |
| Write concurrency | Single writer, many lock-free readers; one read-write process or many read-only processes per bundle | Analytics is read-heavy; no conflict detection or lock manager |
| Bulk writes before MVCC | Ingest, append ingest, `write`-mode results, and materialization are generation writes, available in 0.1 | Persisting results doesn't wait for the WAL/MVCC milestone |
| On-disk form | Directory bundle `name.hop/` with an atomically switched manifest | Per-file mmap, crash-safe generation switches, simple GC |
| I/O | mmap default; buffered `pread` mode behind the same VFS, measured in M0 | mmap is simplest and fastest for read-mostly data, but has known pathologies for larger-than-RAM random access |
| ID width | Chosen per bundle at runtime (u32 when the counts fit, else u64), both compiled into one binary | Keeps the single binary; halves topology size for most graphs |
| ID scope | Per-namespace logical IDs; columns scoped to ID ranges | Heterogeneous graphs without global ID collisions or mostly-null columns |
| Execution model | Factorized vectors plus multiway intersection, on a morsel-driven push pipeline | Avoids intermediate blowup, which is Kùzu's main engine advantage |
| Projections | Views (bitset masks, on-the-fly orientation and aggregation, derived partitions), never copies of the stored graph | GDS's copy-into-heap projection is what limits it on a laptop |
| Algorithm API | GDS's five modes (`stream`, `stats`, `mutate`, `write`, `estimate`) and common configuration; stable and beta tiers | Familiar to GDS users; `estimate` fails runs that won't fit before they start |
| Algorithm speed | Decoded-topology cache for iterative algorithms, ingest-time vertex reordering, push/pull frontier switching, synchronization-light kernels; per-algorithm targets against NetworKit and GAPBS | Compressed, paged storage must not cost in-RAM speed |
| Text property data | Always imported into native columns | Text can't be randomly accessed or pushed down efficiently |
| Columnar property data | Attached (virtual) by default; can be materialized | No copy for Parquet/Arrow/NumPy; hot columns can be imported |
| Remote data | Imported (scanned in place only through `LOAD FROM`) | Remote files can't be memory-mapped |
| Web UI | Native engine + local server + browser app | Browsers can't hold billion-edge graphs; one engine for every surface |
| Python binding | C ABI loaded via `ctypes`; the library does not link `libpython` | One ABI for Python and future R/Julia/Node bindings; no per-Python-version builds |
| Query language | Cypher, accepting selected Kùzu-dialect forms, plus a Python fluent API | Most widely known graph query language; eases migration from Kùzu |
| Extensibility | Extension ABI from M0; everything built in for 0.1; loadable extensions post-1.0 | Keeps the core lean as optional features grow |

## Competitive Position

### Kùzu and Its Successors

Kùzu was the reference "DuckDB for graphs": an embedded, columnar, Cypher graph database. Its repository was archived on October 10, 2025, with 0.11.3 as the final release. LadybugDB is the actively maintained community fork. That shapes HopGraph's position in two ways: Kùzu's engine design is the bar HopGraph must meet, and Kùzu's users need a migration path.

**Where Kùzu set the bar, and HopGraph's response**

| Kùzu strength | HopGraph response |
| :--- | :--- |
| Factorized query processing and worst-case optimal joins | Adopted (architecture §3.7) |
| Broad Cypher, `LOAD FROM`, `COPY … TO` | Adopted in the 0.1 language surface (architecture §3.1) |
| PyG remote backend for out-of-core GNN training | Adopted (architecture §4.3) |
| Algorithm extension (PageRank, WCC, SCC, Louvain, k-core) | A larger catalog that runs on the live CSR with no projection step (architecture §4) |
| Vector and full-text search extensions | Post-1.0 (PLAN T2) |
| Attaching DuckDB, Postgres, and SQLite | Not planned; Arrow interop plus a DuckDB extension instead |
| WASM build and many language bindings | Post-1.0 (PLAN T4, T6) |

**Where HopGraph differs by design**

| Area | Kùzu | HopGraph |
| :--- | :--- | :--- |
| Schema | Node and REL tables declared before loading | Inferred by the sniffer; constraints optional |
| Input layouts | `COPY` into declared tables | Edge lists, adjacency lists, `mixed` files, positional and keyed features, `edge_index` arrays, remote URLs |
| Undirected graphs | Directed storage; undirected matching in queries | Undirected relationship types stored once, with defined degree and pattern semantics |
| Labels | One table per node | Multi-label nodes; per-file ID namespaces give the same heterogeneity |
| Property data | Copied into the database | Columnar sources attached in place |
| Explorer | Separate application (run as a Docker container) | Built into the binary, in-process, offline |
| Getting started | Schema, then `COPY` | `hopgraph edges.csv` |
| Migration | — | Imports Kùzu/LadybugDB `EXPORT DATABASE` directories |

**Risk**: LadybugDB offers Kùzu's mature engine for free. HopGraph has to win on ingest, scale on a laptop, analytics, and developer experience, not on Cypher breadth alone.

### Neo4j Graph Data Science

GDS (version 2026.10) is the most complete graph analytics library: about 60 algorithms in production, beta, and alpha tiers; five execution modes including memory `estimate`; native, Cypher, and Apache Arrow projections; ML pipelines with a model catalog; a Pregel API; and a Python client. For HopGraph's user its costs are structural. It runs inside a Neo4j server, and every analysis needs a projected graph held in JVM heap memory, whether that projection is read from the Neo4j store or streamed in over Arrow. The Community Edition also caps algorithm concurrency at 4 (GDS system requirements, 2026.10).

| GDS capability | HopGraph response |
| :--- | :--- |
| Algorithm breadth | The 0.1 catalog covers the production-tier algorithms data scientists use most (architecture §4.1); the rest is in PLAN T8 |
| `stream` / `stats` / `mutate` / `write` / `estimate` | Adopted (architecture §4.2) |
| Native, Cypher, and filtered projections | Projections as views plus derived relationship types (architecture §4.4), with no heap copy |
| Topological link prediction, relationship splitting | Adopted, 0.1 |
| FastRP, KNN, node similarity | Adopted, 0.1; Node2Vec and HashGNN in T8 |
| GraphSAGE, ML pipelines, model catalog | GraphSAGE through the PyG backend (architecture §4.3); pipelines and model catalog are non-goals |
| Pregel API | Python neighborhood aggregation in 0.1 (architecture §4.6); Rust vertex programs in T7 |
| `seedProperty` incremental runs | Adopted (`seed_property`) |
| Arrow Flight import/export | Not needed: in-process zero-copy Arrow |

### NetworKit and GAPBS

NetworKit is a C++/OpenMP toolkit with Python bindings. It keeps each node's neighbors in an in-memory dynamic array (`std::vector`) and offers a broad parallel algorithm set (parallel Louvain and Leiden, approximate betweenness and closeness, k-core, diameter), plus generators and dynamic algorithms. The GAP Benchmark Suite (GAPBS) provides reference CSR kernels (BFS, SSSP, PageRank, connected components, betweenness, triangle count) that approximate the practical ceiling for shared-memory speed.

- **In RAM**: Both read raw neighbor arrays, while HopGraph decodes compressed blocks. The decoded cache, the fixed-width encoding option, vertex reordering, and synchronization-light kernels (architecture §4.5) exist to close that gap. PLAN.md sets per-algorithm targets against both.
- **Beyond RAM**: NetworKit stores 8-byte node IDs per adjacency entry, and directed graphs keep both in- and out-lists. Twitter-2010 should therefore need roughly 25 GB before allocator overhead and not load on the 16 GB reference machine ([INFERENCE]; M0 measures it), while HopGraph's compressed, paged CSR runs there. A 64 GB secondary machine measures what paging costs against NetworKit's in-memory speed.
- **Breadth**: NetworKit's sampled centralities with error guarantees and its generators are adopted for 0.1; dynamic algorithms are in T8.

### Others

These are design hypotheses. The benchmark harness (PLAN.md, M0) validates them.

| Versus | HopGraph's difference |
| :--- | :--- |
| NetworkX / igraph / graph-tool | Graph doesn't have to fit in RAM; persisted and instantly reopened; query language, typed properties, and UI included |
| DuckDB + DuckPGQ (SQL/PGQ) | Graph-native topology (CSR per relationship type) instead of join-based traversal; graph algorithms and explorer built in. Complementary through Arrow |
| Neo4j (database) | Embedded and local-first instead of a server; vectorized execution instead of row-at-a-time |

## Technical Specifications

- **Language**: Rust (core engine, C ABI, CLI, server); Python (bindings); TypeScript (web explorer)
- **Core dependencies**: Arrow and Parquet crates, Roaring bitmaps, a memory-map crate, an object-store client for remote URLs. The core crates are kept WASM-compatible (mmap and remote I/O live behind the VFS layer)
- **Platforms**: Linux, macOS, Windows (x86-64, arm64); WebAssembly post-1.0
- **Memory model**: Memory-mapped immutable files with OS-managed paging (or buffered I/O); explicit memory limit with spilling for engine allocations
- **Concurrency**: Lock-free snapshot reads; single writer
- **Query language**: Cypher with HopGraph procedures (`hopgraph.*`) and schema procedures (`db.schema.*`)
- **APIs**: Python first; CLI; C ABI

## Roadmap

[PLAN.md](PLAN.md) holds the milestone plan. In summary: **0.1 "Analyst preview"** (ingest from files and URLs, storage, Cypher reads, Python, a GDS-class algorithm catalog with projections and persisted results, GNN backend, web explorer) → **1.0** (transactional writes, MVCC, indexes, constraints, format stability) → **post-1.0 tracks** (knowledge graph & GraphRAG, time travel, more formats, WASM build, JIT, more bindings, loadable extensions, graph ML).
