# HopGraph Build Plan

How HopGraph gets built, in dependency order. **What** it is and **why** is in [DESIGN.md](DESIGN.md); **how** each part works is in [architecture.md](architecture.md); vocabulary is in [CONCEPTS.md](CONCEPTS.md). This plan contains no implementation. Each milestone lists deliverables, the decisions it closes, and acceptance criteria that can be checked.

## Ground Rules

- **Greenfield, Rust (stable)**, one engine behind every surface (architecture invariant 4).
- **Measure first**: The benchmark harness and reference datasets exist before the engine (M0). Every performance claim in the docs is a target until the harness confirms it.
- **The laptop is the test machine**: Acceptance runs use the reference machine (16 GB RAM, 8 cores, NVMe SSD) or an equivalent CI runner limited to 16 GB, with `memory_limit` at its default.
- **Correctness oracles**: Algorithm results are compared against NetworkX/igraph on small graphs and against NetworKit and Neo4j GDS on shared benchmark graphs. Property scans and aggregations are compared against DuckDB on the same files, and Cypher against a selected subset of the openCypher TCK and against Kùzu 0.11.3 on shared queries.
- **Speed bars**: NetworKit and GAPBS for in-memory algorithms; Neo4j GDS for end-to-end analytics workflows (load, project, run).
- **DuckDB is the experience bar**: The parity table in [DESIGN.md](DESIGN.md#local-developer-experience) is a checklist; each row closes in the milestone it names.
- **Docs move with the code**: A milestone isn't done until architecture.md matches what was built.

## Releases

| Release | Milestones | User-visible outcome |
| :--- | :--- | :--- |
| 0.1 "Analyst preview" | M0–M6 | Ingest any supported layout from files or URLs (or query files in one call), query with Cypher, run a GDS-class algorithm catalog with projections, memory estimation, and persisted results, train GNNs out of core, and explore in the browser. Bundles grow by append ingest; data moves across versions by dump/restore or rebuild |
| 1.0 | M7 | Transactional writes, constraints, secondary indexes; bundle format stability |
| Post-1.0 | Tracks T1–T8 | Knowledge graph & GraphRAG, time travel, more formats, WASM, JIT, more bindings, loadable extensions, graph ML |

```mermaid
flowchart LR
  M0[M0 Foundations] --> M1[M1 Ingest + topology]
  M1 --> M2[M2 Properties, labels, features, remote]
  M2 --> M3[M3 Query engine + CLI]
  M1 --> M4[M4 C ABI + Python]
  M3 --> M4
  M3 --> M5[M5 Analytics + GNN backend]
  M4 --> M5
  M3 --> M6[M6 Web explorer]
  M4 --> M6
  M5 --> R01((0.1))
  M6 --> R01
  R01 --> M7[M7 Writes + MVCC]
  M7 --> R10((1.0))
  R10 --> T[Post-1.0 tracks]
```

M4's C ABI and Python skeleton start after M1 (open a bundle, ingest, stats) and grow with M3. M5's PyG backend needs M4's Python package. M5 and M6 run in parallel. The web app's frontend can start in M1 against a mocked API built from the M0 API contract.

---

## M0 — Foundations

**Goal**: Everything later milestones are measured against, and the decisions that would be expensive to change later. The ordered, owned task breakdown is in [M0-TASKS.md](M0-TASKS.md).

**Deliverables**

- Rust workspace with the crates of architecture §10 (empty where not yet needed); CI on Linux, macOS, Windows (x86-64 and arm64) with a 16 GB memory-capped job.
- **Bundle format spec v0** (architecture §1.0): manifest fields, generation layout, generation-write protocol, `specs/` contents, file kinds, checksum scheme, lock semantics and lock-conflict reporting, version rule.
- **Ingest spec schema** (architecture §2.1): every field (including namespaces), its default, and its sniffer source, written as a reference document.
- **Web API contract** (architecture §7.1): endpoints, payloads, Arrow stream framing, auth token, write opt-in, cancellation.
- **Extension ABI design** (architecture §6.6): registration points for readers, URL schemes, functions, procedures, and index types. Built-in features use it from M1 onward.
- **Settings model** (architecture §6.5): names, defaults, scopes, and sources.
- **Benchmark harness**: scripted dataset download with pinned sources and checksums (a one-time conversion to plain text where a source isn't text), scenario runner, peak-RSS and wall-time capture, hardware counters (cycles and instructions per byte or per edge) where the OS exposes them, result history.
- **CI performance-regression gate**: kernel micro-benchmarks on every pull request, compared with `main` on instruction counts and wall time, failing beyond a noise-derived threshold.
- **Dataset list**: soc-LiveJournal1, com-Orkut, Twitter-2010, com-Friendster, ogbn-arxiv, ogbn-products, ogbn-papers100M, and LDBC SNB SF1 (as a Kùzu 0.11.3 export).
- **Baselines**: DuckDB (scans, aggregations, join-based k-hop) and DuckPGQ. For algorithms: NetworKit (every algorithm it shares with the 0.1 catalog), GAPBS (BFS, SSSP, PageRank, connected components, betweenness, triangle count), igraph, and Neo4j GDS Community Edition (end-to-end load + project + run; its 4-core concurrency cap is recorded with every result). Kùzu 0.11.3 and the current LadybugDB release (ingest, k-hop, cyclic patterns, `UNWIND` + `MERGE` write path, Cypher result oracles). PyG in-memory loaders (GNN sampling).
- **Secondary machine**: A 64 GB, 8-core workstation runs NetworKit, GAPBS, and GDS on graphs that don't fit in 16 GB, to measure HopGraph's paging cost against in-memory baselines. HopGraph itself is always measured on the 16 GB reference machine.
- **Topology layout study**: Decode overhead of compressed vs. fixed-width partitions, with and without the decoded cache, and the locality gain of each `reorder` option, for PageRank, BFS, WCC, and triangle count on soc-LiveJournal1, com-Orkut, and Twitter-2010 (architecture §4.5).
- **I/O mode study**: mmap vs. buffered `pread` on larger-than-RAM random access (k-hop and feature fetch on Twitter-2010 and ogbn-papers100M features) and on sequential scans. It sets the `io_mode` default and decides whether `auto` ships (architecture §1.3).
- **Messy-input corpus**: small fixture files covering every role, layout, container, dialect, and error case in architecture §2. That includes delimiters, whitespace runs, quotes with embedded newlines, BOM, comments, missing headers, ragged rows, mixed types, gzip/zstd, globs, positional and keyed features, `mixed` files, reciprocal undirected pairs, self-loops, duplicate edges, namespaces with colliding IDs, `.npy` and stored/compressed `.npz`, `edge_index` arrays, Kùzu export directories, and remote fixtures served by a local HTTP and S3-compatible test server.

**Decisions closed in M0**

| Decision | Options | Criterion | Record |
| :--- | :--- | :--- | :--- |
| Cypher parser | Hand-written recursive descent vs. parser generator | Error-message quality, compile time, ease of Kùzu-dialect forms | [0002](decisions/0002-cypher-parser.md) |
| Morsel scheduler | Custom work-stealing vs. adapting an existing work-stealing pool | Control over degree-aware splitting and cancellation | [0003](decisions/0003-morsel-scheduler.md) |
| Factorized vector representation | Group-tree layout and flattening rules | Measured on 2-hop aggregates through Twitter-2010 supernodes | [0004](decisions/0004-factorized-representation.md) |
| HTTP stack | Minimal embedded server vs. full async framework | Binary size, dependency count | [0005](decisions/0005-http-stack.md) |
| Remote I/O client | Object-store crate vs. per-provider SDKs | Binary size, provider coverage, credential chains | [0006](decisions/0006-remote-io-client.md) |
| Graph renderer | sigma.js vs. cosmos (or other WebGL renderer) | Frame rate at 50k elements, bundle size, license | [0007](decisions/0007-graph-renderer.md) |
| `io_mode` default | `mmap`, `buffered`, or `auto` | I/O mode study above | [0008](decisions/0008-io-mode.md) |
| `topology_encoding` default and decoded-cache policy | Compressed, fixed, or per-partition choice; when iterative algorithms decode | Topology layout study above | [0009](decisions/0009-topology-encoding.md) |
| `reorder` default | `none`, `degree`, or `bfs` | Topology layout study above | [0010](decisions/0010-reorder.md) |
| License | Permissive (MIT/Apache-2.0) vs. other | Adoption goals | [0001](decisions/0001-license.md) |

**Acceptance**: The harness reproduces every baseline in [Performance Targets](#performance-targets) on the reference machine. The corpus has an expected-outcome file per fixture. All spec documents are reviewed and consistent with architecture.md.

**Status**: accepted on 2026-12-22 with three carry-overs blocked on hardware (the CI regression gate, the Windows I/O study, and the 64 GB baselines); see the [M0 acceptance report](bench/acceptance/M0.md).

## M1 — Ingest and Topology

**Goal**: Any supported edge input → a bundle (or a temporary database) that opens instantly, under bounded memory. This is the critical path of the project. The ordered, owned task breakdown is in [M1-TASKS.md](M1-TASKS.md).

**Deliverables**

- Readers: delimited text (SIMD structural indexing; exact parallel chunking that includes files with quoted newlines, architecture §2.5), JSON Lines, Parquet, Arrow IPC, `.npy`/`.npz` (`edge_index` arrays); gzip/zstd; globs and directories. All are registered through the extension ABI.
- Continuous fuzzing of the sniffer and every reader, seeded from the corpus, as simdjson does for its parsers.
- Sniffer for dialect, header, types, roles, and mapping (architecture §2.3), with confidence flags and `sniff_strict`; `hopgraph sniff`.
- Roles `edges`, `adjacency`, `mixed` (edge records), plus node IDs from `nodes` files (properties come in M2).
- ID resolution: namespaces; dense-integer fast path; out-of-core dictionary; persisted `physical_of` / `logical_of` (architecture §1.2).
- Out-of-core bucketed CSR builder: `out`/`in` and symmetric `both` partitions; global edge-ID ranges; sparse directories; blocked delta/bit-packed encoding; runtime u32/u64 width (architecture §1.1, §2.5).
- Directedness per relationship type, `duplicates` and `on_missing_endpoint` policies, reciprocity and self-loop reporting.
- Bundle writer and reader: generations and generation writes, atomic manifest switch, per-generation `specs/` and attached registry, `LOCK` with holder-naming errors, checksums, `hopgraph verify`.
- Generation reclamation, including deferred deletion on Windows (architecture §1.0).
- Append ingest into an existing bundle (architecture §2.5).
- Temporary databases and `save` (architecture §2.8).
- `hopgraph rebuild` (architecture §6.7).
- Settings: `memory_limit`, `threads`, `temp_directory`, `io_mode`, `progress`, `sniff_strict`; spill directory rules (architecture §1.3).
- VFS with both I/O modes.
- Ingest options `reorder` (default `none`, [decision 0010](decisions/0010-reorder.md)) and `topology_encoding` (default `fixed`, [decision 0009](decisions/0009-topology-encoding.md)) (architecture §1.2, §4.5).
- Error reporting and rejects (architecture §2.6); progress and cancellation.
- `hopgraph ingest`, `hopgraph stats` (counts, degree distribution, reciprocity).

**Acceptance**

- Every fixture in the corpus ingests to its expected graph (node/edge counts, adjacency, directedness, namespaces), or fails with its expected error message. The `remote/` and `kuzu/` fixtures need M2's readers and are accepted in M2.
- Every delimited-text fixture, including those with quoted newlines and backslash-escaped quotes, produces identical output with 1 and 8 threads and under every forced `simd_tier`.
- Twitter-2010 and com-Friendster (undirected) meet the ingest, peak-RSS, size, and reopen targets.
- Append ingest of a second edge file into Twitter-2010 rewrites only the touched relationship types and matches a from-scratch ingest of both files.
- Killing the process at random points during ingest or append ingest always leaves a bundle that opens to the previous generation and passes `verify`.
- After 20 consecutive generation writes with no open readers, the bundle holds only the current generation; with a reader open, its generation survives until the reader closes (on all three OSes).
- Neighbor lists read back equal the input edge multiset per node, for every layout, both ID widths, both topology encodings, and every `reorder` option (compared through logical IDs).
- `rebuild` reproduces a bundle identical in content to the original.
- Opening a locked bundle fails with an error that names the holding process.

## M2 — Properties, Labels, Features, Remote

**Goal**: The Coat and the Contract: typed properties, labels, features, attach vs. import, and data from anywhere.

**Deliverables**

- Native Arrow IPC columns with ID-range segments (architecture §1.4A): narrowest integer width, string-view, dictionary-encoded strings, timestamps with time zone, decimal, list, struct, feature columns, validity bitmaps, correct `null_count`.
- Virtual columns for Parquet (projection/predicate/`LIMIT` pushdown, bounded page cache), Arrow IPC, `.npy`, and stored `.npz` members. Compressed `.npz` members imported by streaming decompression. Attached-file registry with fingerprints; `refresh` and `materialize` as generation writes.
- Roles `nodes`, `node_features`, `edge_features`, and the property columns of `edges` and `mixed` files; keyed and positional feature alignment; feature-column packing.
- Remote inputs: `http(s)`, S3, GCS, Azure, Hugging Face (architecture §2.2), with credential chains, retries, and progress.
- Kùzu/LadybugDB `EXPORT DATABASE` import (architecture §2.2).
- In-memory frame ingest (Arrow PyCapsule, Polars, pandas, NumPy) through the C ABI, used by M4.
- Catalog: labels (fixed and from columns, multi-label bitsets), namespaces, relationship types with directedness and endpoint labels, inferred types, default names; statistics gathered during ingest.

**Acceptance**

- The corpus's `remote/` and `kuzu/` fixtures ingest to their expected graphs or fail with their expected errors.
- Property values read back by logical ID equal the source files for every fixture (including nulls, mixed types, list-valued labels, time zones, colliding namespaced IDs).
- A heterogeneous fixture with 50 labels and disjoint property sets uses no more column storage than the sum of its per-label data (no full-length mostly-null columns).
- Attaching a modified Parquet file is detected on open, and `refresh` recovers.
- ogbn-products ingests from its plain-text CSV.gz files (edges, node features as one 100-dim feature column, labels) within target.
- ogbn-papers100M ingests from OGB's compressed `data.npz` within target. Afterwards, its feature column serves random 1,024-row batches with RSS within `memory_limit`.
- Ingesting the same edge list from a local file and from the S3-compatible test server yields identical bundles.
- A Kùzu 0.11.3 export of LDBC SNB SF1 imports, with node, edge, and property counts and values matching the export.

## M3 — Query Engine and CLI

**Goal**: The Brain, the Hooves, and the terminal: Cypher reads at DuckDB-class speed, in a DuckDB-grade CLI.

**Deliverables**

- Parser and binder for the 0.1 language surface (architecture §3.1), including the selected Kùzu-dialect forms; parameters; `EXPLAIN` / `PROFILE`; nearest-name suggestions in errors.
- Morsel scheduler with work stealing and degree-aware splitting; cancellation and progress.
- Factorized batches with `Flatten`; `Intersect` for cyclic patterns (architecture §3.7).
- Operators of architecture §3.2 except the write and index operators, including `LoadFrom` (files, URLs, frames) and `CopyTo`; SIMD kernels with runtime dispatch.
- Rule-based rewrites; CBO v1 (cardinality and degree statistics, entry-point selection, Parquet fetch pricing, `Intersect` selection); plan cache.
- Zero-allocation and direction-optimizing BFS; shortest paths; undirected pattern semantics (architecture §3.5).
- Spillable aggregation and sort under `memory_limit`.
- `db.schema.*`, `hopgraph.sniff` / `hopgraph.ingest`, and `hopgraph.set` / `hopgraph.settings` procedures.
- CLI (architecture §6.2): every invocation form (temporary database from files, `-c`, stdin, output flags) and the REPL with completion, highlighting, multi-line editing, history, truncation, progress bar, and dot-commands.

**Acceptance**

- The selected openCypher TCK subset passes. Results match DuckDB oracles for property queries and Kùzu 0.11.3 oracles for shared graph queries over the same data.
- Shared queries over the imported LDBC SNB SF1 export return the same results in Kùzu 0.11.3 and HopGraph.
- Filter+aggregate on an attached Parquet column is within target of DuckDB on the same file.
- k-hop, filter+traverse, factorized-aggregate, and cyclic-pattern targets are met on soc-LiveJournal1 and Twitter-2010.
- A query over a supernode (Twitter-2010's highest-degree node) uses all cores (degree-aware splitting verified by per-core utilization).
- Every long-running query cancels within 100 ms of the request.
- `LOAD FROM` on a remote Parquet file reads only the referenced columns and matching row groups (verified by bytes fetched).
- Scripted terminal tests drive the REPL: completion, multi-line input, Ctrl-C cancellation, and `-c` / stdin exit codes.

## M4 — C ABI and Python

**Goal**: The Skin: data scientists use HopGraph from Jupyter as naturally as Polars or DuckDB.

**Deliverables**

- `hopgraph-capi`: open/close, settings, ingest, query, Arrow C Data and Stream exports, caller-owned stream registration, procedures, progress callbacks, cancellation.
- Python package (ctypes): `connect`, `hopgraph.query` (default connection), `read_graph`, `save`, `sniff`, `ingest`, `query` (`.show()`, `.pl()`, `.df()`, `.arrow()`, `.numpy()`), `schema`, `graph`, settings, `refresh`, `materialize`, `dump`/`restore`, the fluent API with its defined Polars-expression subset, and Jupyter display of results and schema.
- `LOAD FROM df` replacement scans for Polars, pandas, and Arrow objects in the caller's scope.
- `hopgraph dump` / `restore` (architecture §6.7).
- `hopgraph.datasets` and `hopgraph datasets` (architecture §6.8).
- Exports: SciPy CSR, PyG, DGL, NetworkX (bounded), CSV, Parquet, GEXF, GraphML.
- DuckDB interop in both directions (architecture §6.3).
- Distribution: wheels for all platforms bundling the shared library and CLI (web assets are added in M6); standalone CLI through GitHub releases, Homebrew, winget, and an install script.

**Acceptance**

- Results reach Polars/pandas without a copy (verified by buffer identity).
- DuckDB queries a HopGraph result, and HopGraph ingests a DuckDB query result, with tests in both directions.
- Unsupported fluent-API expressions raise errors that name the expression.
- `dump` → `restore` round-trips every corpus fixture with identical query results.
- A notebook walkthrough (`read_graph` → query → `save` → export to PyG) runs end-to-end on a clean machine on every platform.
- The same wheel works on every supported CPython version.

## M5 — Analytics and GNN Backend

**Goal**: GDS-class breadth (architecture §4.1, §4.2, §4.4) at NetworKit/GAPBS-class speed on graphs that fit in RAM, still running on graphs that don't, plus GNN training at papers100M scale.

**Deliverables**, in four waves so that the framework and the hottest kernels land first:

1. **Framework**: Projections as views (masks, orientation, aggregation, derived relationship types, edge splits, named projections); all five modes, with `estimate` checks before every run; the common configuration keys; stable and beta tiers; decoded cache; frontier push/pull switching; `aggregate_neighbors`; graph generators (architecture §4.2, §4.4–§4.7).
2. **Core kernels**: BFS, SSSP (Dijkstra, delta-stepping), PageRank, WCC, SCC, triangle count, k-core, label propagation, Louvain, Leiden, betweenness (exact and sampled), and degree statistics. These are the kernels benchmarked against GAPBS and NetworKit.
3. **Breadth**: The rest of the 0.1 catalog in architecture §4.1 (remaining statistics, paths, and centralities; bridges and articulation points; clique counting; similarity; KNN; link-prediction functions).
4. **ML**: FastRP; random-walk-with-restart sampling; PyG `FeatureStore` / `GraphStore` backend with in-engine neighborhood sampling (architecture §4.3).

All algorithms are exposed as Cypher procedures (`hopgraph.algo.*`, `hopgraph.algo.beta.*`) and Python `g.algo.*`, with weighted variants reading edge property columns.

**Acceptance**

- Every algorithm matches NetworkX/igraph on a suite of small graphs (directed, undirected, weighted, with self-loops and multi-edges), within tolerance for iterative and randomized algorithms given the seed. Sampled algorithms meet their declared (ε, δ) on graphs where exact results are computable.
- Algorithms shared with NetworKit and GDS agree with them on soc-LiveJournal1 within tolerance (community algorithms compared by modularity, not labels).
- Per-algorithm speed targets in [Performance Targets](#performance-targets) are met against GAPBS and NetworKit (in RAM), on Twitter-2010 / com-Friendster within `memory_limit`, and against GDS end to end.
- `estimate` predicts peak memory within 20% of the measured value for every algorithm on the benchmark graphs, and a run predicted not to fit fails before starting.
- Algorithms on a filtered projection give the same results as on an equivalent ingested subgraph, without copying the stored graph (verified by RSS).
- `write` results survive reopen; a process killed during a `write` leaves the previous generation intact.
- Results are reproducible for a fixed seed and thread count.
- The M4 notebook walkthrough, extended with an algorithm run (`stream`, then `write`), runs end-to-end on a clean machine on every platform.
- A GraphSAGE training run with `NeighborLoader` on ogbn-papers100M completes an epoch within `memory_limit`, and sampling throughput meets its target.

## M6 — Web Explorer

**Goal**: The Window: see and explore any bundle or file from a browser, served by the same process.

**Deliverables**

- `hopgraph-server` per the M0 API contract: localhost binding, session token, read-only default with write opt-in, Arrow IPC streams, progress, cancellation, element budget enforcement.
- Web app (architecture §7.2): overview, search (ID lookup; equality/prefix scan), sampling, expansion with supernode capping, WebGL rendering with GPU layout, encodings from properties and `mutate` columns, coarsened view by any categorical column, Cypher workspace with result table and profile, ingest screen, exports, selection back to Python. Algorithms launched from the explorer show their `estimate` first.
- `hopgraph ui` (on a bundle or on files), REPL `.ui`, Python `db.ui()` (inline in Jupyter).
- Web assets embedded in the CLI binary and the wheel.

**Acceptance**

- UI targets met on Twitter-2010.
- Requests without the token are rejected; the server is unreachable from other hosts by default.
- Without `--allow-writes`, write actions are unavailable on existing bundles.
- A query that would exceed the element budget is truncated with a visible notice, never sent whole.
- The explorer works fully offline; the asset size is within budget.
- Scripted browser tests cover open → overview → search → expand → color by PageRank → export.
- **Time to first insight**: On a clean machine, `pip install hopgraph` → `hopgraph.datasets.load("soc-LiveJournal1")` → PageRank → explorer colored by it takes under 5 minutes, excluding download time.

## M7 — Writes, MVCC, and Durability (1.0)

**Goal**: The Pulse: the bundle becomes a database that can be safely edited and enriched transactionally.

**Deliverables**

- Delta Tier for topology and properties; single-writer MVCC with CSN snapshots (architecture §5.1).
- WAL with `full`/`relaxed` durability (the `durability` setting), recovery, pre-commit validation.
- `CREATE`, `MERGE`, `SET`, `DELETE`, `DETACH DELETE`; overflow JSON for untyped keys; patches over virtual columns.
- Tombstones; checkpoint; compaction with renumbering.
- Uniqueness and existence constraints (including Kùzu primary keys on imported exports); secondary hash indexes (`CREATE INDEX`); `IndexLookup`.
- Transactional algorithm `write`.
- Bundle format freeze and `hopgraph migrate`.

**Acceptance**

- Crash tests: killing the process at random points during writes, checkpoint, and compaction always recovers to the last committed CSN with no lost or partial transactions.
- Snapshot tests: long-running readers see a stable state while the writer commits and checkpoints.
- An `UNWIND` + `MERGE` ingest is idempotent: rerunning it changes nothing.
- Write-path throughput target met.

---

## Post-1.0 Tracks

Ordered by expected value to the primary user. Each track starts with its own short design review against architecture.md.

| Track | Scope | Depends on |
| :--- | :--- | :--- |
| T1 Formats | Matrix Market, METIS, GraphML, GML, GEXF, Pajek import | M1 reader framework |
| T2 Knowledge graph & GraphRAG | Vector index + `VectorSearch` (architecture §8.1), full-text index (also used by explorer search), entity-resolution primitives (§8.2), relationship phrasing and grounding (§8.3), RDF/SKOS import (§8.4), schema hardening | M7 |
| T3 Time travel | Retention policy, CSN-targeted reads, snapshot diff (architecture §5.4) | M7 |
| T4 WASM build | Core crates with the in-memory VFS for small graphs in the browser or documentation | M3 |
| T5 JIT | Fused-loop code generation, adopted only if the harness shows a gain | M3 |
| T6 Bindings and interop | R / Julia / Node bindings on the C ABI; a DuckDB extension that scans `.hop` bundles | M4 |
| T7 Loadable extensions | Extension repository, signing, install/load/autoload; moving remote I/O, vector search, and RDF out of the core binary; Rust vertex programs (Pregel-style) through the extension ABI (architecture §4.6, §6.6) | M0 ABI, M7 |
| T8 Graph ML | Node2Vec and HashGNN embeddings, influence maximization (CELF), max flow and min-cost flow, Steiner trees, speaker-listener LPA, graph coloring, incremental (dynamic) algorithm updates after transactional writes (architecture §4.1) | M5, M7 |

---

## Performance Targets

Targets are for the reference machine (ref-mac: Apple M2, 4 performance and 4 efficiency cores, 16 GB). M0-42 recalibrated them against the M0 baselines and spikes; the Basis column gives the measurements each row rests on, and [bench/targets.toml](bench/targets.toml) lists the exact runs in `bench/results/history`. Rows without an M0 baseline keep their initial values until a later milestone can measure them. "RSS" is the process tree's peak resident memory not backed by files: anonymous and shared memory, which can't be reclaimed without swapping ([bench/harness.md](bench/harness.md#measurements) gives the method per OS).

| Scenario | Dataset | Target | Basis |
| :--- | :--- | :--- | :--- |
| Ingest, directed text edge list | Twitter-2010 (≈41.7M nodes, ≈1.47B edges) | ≤ 10 min; peak RSS ≤ 12 GiB | Kùzu and LadybugDB don't ingest it within 14 GiB (`kuzu-`, `ladybug-ingest-twitter-2010`); the CSR spike's in-memory build took 107 s |
| Ingest, undirected text edge list | com-Friendster (≈65.6M nodes, ≈1.8B edges) | ≤ 12 min; peak RSS ≤ 12 GiB | NetworKit doesn't load it within 14 GiB (`networkit-wcc-com-Friendster`) |
| Ingest vs. Kùzu | soc-LiveJournal1 and Twitter-2010 text edge lists | Faster than Kùzu 0.11.3 and the current LadybugDB `COPY` (schema declaration excluded from their time) | LiveJournal, cold: Kùzu 29.2 s, LadybugDB 84.2 s; neither ingests Twitter-2010 within 14 GiB |
| Bundle size, topology only | Twitter-2010 (`out` + `in`, no edge IDs) | ≤ 12 GiB | CSR spike topology: `fixed` 11.56 GiB (the default, decision 0009), `compressed` 7.34 GiB (`csr-bfs-twitter-2010-none-*`) |
| Reopen to first query (cold) | Any bundle | < 1 s | Opening the mapped feature file takes 25 µs cold (`io-rows-papers100M-mmap`) |
| One-call graph from a file | soc-LiveJournal1 text edge list, `hopgraph.read_graph` | ≤ 15 s | Kùzu ingests the file in 29.2 s; `wc -l` reads it in 1.0 s warm |
| 1-hop / 2-hop / 3-hop count, median-degree seeds | soc-LiveJournal1 (≈4.8M nodes, ≈69M edges) | p95 no slower than LadybugDB 0.24, per hop | p95 (ms): LadybugDB 0.14 / 0.16 / 0.32, DuckDB 0.72 / 1.25 / 4.47, Kùzu 1.50 / 2.29 / 12.5; factorized spike 2- and 3-hop 0.017 / 0.035 |
| 2-hop count from the highest-degree node (factorized) | Twitter-2010 | ≤ 20 ms | Factorized spike 6.3 ms; flat 125 ms |
| Triangle count through Cypher `MATCH` (`Intersect`) | soc-LiveJournal1 | Within 2× of the triangle-count algorithm | CSR spike triangle count 1.62 s; Kùzu 226 s and LadybugDB 214 s through `MATCH` |
| PageRank, 20 iterations | Twitter-2010 on 16 GB | ≤ 45 s; ≤ 2× NetworKit on the 64 GB secondary machine | CSR spike 38.6 s cold (`fixed`); NetworKit doesn't load it within 14 GiB |
| WCC | com-Friendster on 16 GB | ≤ 60 s; ≤ 2× NetworKit on the 64 GB secondary machine | CSR spike WCC on Twitter-2010 12.2 s cold; NetworKit doesn't load com-Friendster within 14 GiB |
| BFS, SSSP (delta-stepping), PageRank, connected components, triangle count | soc-LiveJournal1 and com-Orkut (≈3.1M nodes, ≈117M edges), in RAM, 8 threads | Within 1.5× of GAPBS | GAPBS on LiveJournal: BFS 0.023, SSSP 0.22, PageRank 0.38, WCC 0.028, triangles 1.21 s; the CSR spike is 1.3× (triangles) to 10× (WCC) behind |
| PageRank, WCC, Louvain, Leiden, k-core, triangle count, label propagation | soc-LiveJournal1 and com-Orkut, in RAM, 8 threads | No slower than NetworKit | NetworKit on LiveJournal: PageRank 2.89, WCC 0.98, triangles 3.81 s; the CSR spike does them in 0.84, 0.28, 1.62 s |
| Sampled betweenness and top-k closeness | soc-LiveJournal1, same (ε, δ) or k | Within 1.5× of NetworKit | NetworKit: sampled betweenness 12.4 s, top-k harmonic 501 s; top-k closeness didn't finish in 1 h |
| Remaining 0.1 algorithms | soc-LiveJournal1 | Within 2× of NetworKit or igraph where they implement it | `networkit-*` and `igraph-*` on LiveJournal (coverage in bench/baselines/README.md) |
| Strong scaling, 1 → 8 threads, compute-bound | Triangle count on com-Orkut | ≥ 5× speedup | CSR spike 59.4 s → 10.4 s (5.7×); ref-mac's 4 efficiency cores cap the ideal near 6× |
| Strong scaling, 1 → 8 threads, bandwidth-bound | PageRank and WCC on com-Orkut | ≥ 2× speedup | CSR spike PageRank 5.50 s → 2.60 s (2.1×), limited by memory bandwidth; the spike's WCC time is dominated by a serial label pass |
| End-to-end load + project + run (PageRank, WCC, Louvain) | soc-LiveJournal1 | ≤ ½ of GDS Community Edition's time from the same edge list | GDS end to end 53.2 / 46.7 / 115.7 s, over 40 s of it import and start-up; Kùzu ingests the file in 29.2 s |
| FastRP, 128 dimensions | ogbn-products in RAM; ogbn-papers100M written to disk | ≤ 1 min; ≤ 30 min within `memory_limit` | No M0 baseline; unchanged |
| Approximate KNN graph, k = 10 | ogbn-products 100-dim features | ≤ 10 min; recall ≥ 0.9 against exact KNN on a sample | No M0 baseline; unchanged |
| `estimate` accuracy | Every 0.1 algorithm on the benchmark graphs | Predicted peak memory within 20% of measured | No M0 baseline; unchanged |
| R-MAT generator, scale 26, edge factor 16 (≈67M nodes, ≈1.07B edges) | Generated into a bundle | ≤ 3 min; peak RSS ≤ 12 GiB | No M0 baseline; unchanged |
| Filter + aggregate on node properties | 100M-row Parquet file, attached | Within 1.5× of DuckDB on the same file | DuckDB, warm: 0.02–0.37 s across the five filters |
| Feature ingest from text | ogbn-products (≈2.4M nodes, ≈62M edges, 100-dim features) | ≤ 2 min | No M0 baseline; unchanged |
| Delimited-text parsing | soc-LiveJournal1 text edge list, warm cache | ≥ 1 GB/s per core, scaling across 8 cores until memory bandwidth limits it | `wc -l` reads the 1.08 GB file at 1.07 GB/s on one core, warm |
| Ingest from compressed `.npz` | ogbn-papers100M (≈111M nodes, ≈1.6B edges, ≈57 GB features) | ≤ 30 min; peak RSS ≤ 12 GB | No M0 baseline; unchanged |
| Larger-than-RAM feature fetch | ogbn-papers100M feature column | ≥ 150,000 random rows/s from cold in 1,024-row batches; RSS within `memory_limit` | I/O study, mmap with prefetch: 170,098 rows/s on ref-mac (44,715 on pop-os, a 2012 laptop) |
| GNN neighborhood sampling | ogbn-papers100M, fan-out [15, 10, 5], batch 1,024 | ≥ 50% of PyG's in-memory sampler throughput on ogbn-products; RSS within `memory_limit` | PyG NeighborLoader: 10,387 seeds/s with features |
| UI: open → overview rendered | Twitter-2010 | ≤ 2 s | No M0 baseline; the renderer spike (M0-23) held 60 fps at 50,000 elements; unchanged |
| UI: expand to ≤ 5,000 elements | Twitter-2010 | ≤ 200 ms | No M0 baseline; unchanged |
| Time to first insight | soc-LiveJournal1 via `hopgraph.datasets` | < 5 min from `pip install`, excluding download | No M0 baseline; unchanged |
| Write path (M7) | `UNWIND` + `MERGE` batches with a uniqueness index | No slower than LadybugDB 0.24 on 1M soc-LiveJournal1 edges; exactly 1M relationships afterwards | LadybugDB 15.6 s; Kùzu 245 s, leaving 62,459 duplicate relationships |

## Risks

| Risk | Impact | Mitigation |
| :--- | :--- | :--- |
| Text parsing throughput dominates ingest time | Misses ingest targets | simdjson-style structural indexing and exact parallel chunking (architecture §2.5), built first in M1; per-core parse throughput target; profiled early on the M0 datasets |
| Random writes thrash during the CSR build when the graph exceeds RAM | Ingest slows by orders of magnitude | Bucketed, sequential-write builder (architecture §2.5) from the start; no mmap scatter writes |
| String-ID dictionaries larger than RAM | OOM during ingest | Hash-partitioned spill path; tested with a synthetic 500M-distinct-string input in M1 |
| mmap pathologies on larger-than-RAM random access (synchronous faults, TLB shootdowns, eviction) | Traversal and feature fetch stall | Buffered `pread` mode behind the VFS; M0 study sets the default |
| Factorization complexity spreads across every operator | M3 slips | Representation fixed in M0; operators accept flat input and `Flatten` is always correct, so factorization can widen operator by operator |
| Compressed topology loses to raw arrays in RAM | Misses NetworKit/GAPBS targets | Decoded cache, fixed-width option, and reordering, all decided by the M0 topology layout study; per-algorithm targets in CI |
| Algorithm breadth delays 0.1 | Release slips | M5 waves put the framework and core kernels first; breadth ships as beta tier where needed, and anything beyond §4.1 goes to T8 |
| Approximate algorithms silently miss accuracy | Wrong conclusions | Explicit (ε, δ) parameters, achieved error reported by `stats`, and acceptance checks against exact results |
| GDS parity creep (pipelines, model catalog, the full alpha tier) | Scope explodes | Pipelines and model catalog are non-goals; additions beyond §4.1 go through T8 review |
| `estimate` underpredicts | Out-of-memory mid-run despite the check | 20% accuracy acceptance; spilling or a clean error remains the backstop under `memory_limit` |
| Parquet random property fetch after traversal | Slow late projection | CBO pricing, page cache, `materialize`; documented guidance |
| Platform mmap differences (Windows file deletion, no `MAP_POPULATE` on macOS) | Bugs on one OS | The VFS layer owns all platform logic; CI on all three OSes from M0 |
| Remote I/O dependencies bloat the binary | Footprint goal missed | Object-store client chosen by size in M0; moved to an extension in T7 if needed |
| Pre-1.0 format churn strands users' bundles | Lost work, distrust | `dump`/`restore` and `rebuild` from M1/M4; release notes flag format changes |
| Dataset sources move or change format (e.g. Twitter-2010 mirrors, OGB layouts) | Benchmarks and acceptance break | Pinned sources and checksums in M0; harness keeps its own converted copies |
| LadybugDB (Kùzu's maintained fork) closes the gap | Weaker differentiation | Win on ingest, laptop scale, analytics, explorer, and DX; Kùzu export import gives its users a path over |
| Cypher scope creep | Delays 0.1 | Fixed 0.1 language surface; the TCK subset plus Kùzu oracles define done |
| UI scope creep | Delays 0.1 | Feature list fixed in architecture §7.2; anything else goes post-1.0 |
| Sniffer guesses wrong silently | Wrong graph, user distrust | Low-confidence guesses fail with an explicit override hint (`sniff_strict`); the spec is always reviewable |
| Undirected semantics differ from user expectations | Wrong analytics results | Conventions documented (architecture §2.4, §3.5); oracle tests against NetworkX |

## Definition of Done (every milestone)

- Acceptance criteria pass in CI on all supported platforms, plus the reference-machine benchmark run.
- architecture.md, DESIGN.md (including the DuckDB parity table), and CONCEPTS.md reflect what was built; any divergence is resolved in the docs or the code before the milestone closes.
- User-facing docs (Python API reference, CLI help, ingest-spec reference, settings reference) cover every new surface.
