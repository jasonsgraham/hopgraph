# Crates

The Rust workspace of [architecture.md §10](../architecture.md). Every crate exists from M0-02, empty until its milestone fills it in.

| Crate | Contents | May depend on |
| :--- | :--- | :--- |
| `hopgraph-core` | Types, ID width generics, bitsets, catalog, statistics, errors, settings, the work-stealing pool, extension registry, OS file layer under the VFS | — |
| `hopgraph-storage` | Bundle and generations, VFS (mmap with hints and positioned-read scans, in-memory, object store), topology, property columns, ID index, dump/restore | core |
| `hopgraph-compute` | SIMD kernels, traversal kernels, spillable hash tables and sort | core |
| `hopgraph-ingest` | Sniffer, readers, ingest spec, ID resolution, out-of-core CSR builder, `LOAD FROM` scans | core, storage |
| `hopgraph-query` | Cypher parser, binder, function library, planner, cost-based optimizer, plan cache | core |
| `hopgraph-runtime` | Push pipeline over factorized batches and physical operators, run as morsels on core's pool | core, compute, storage |
| `hopgraph-graph` | Algorithms and modes, projections, decoded cache, samplers, generators, exporters | core, compute, storage, runtime |
| `hopgraph-txn` (1.0) | WAL, single-writer MVCC, tombstones, checkpoint, compaction | core, storage |
| `hopgraph-index` (1.0) | Secondary hash indexes | core, storage |
| `hopgraph-capi` | C ABI (`libhopgraph_c`) and Arrow C Data/Stream exports; the one engine facade | core, storage, ingest, query, runtime, graph, txn, index |
| `hopgraph-server` | In-process HTTP server for the web explorer | core, capi |
| `hopgraph-cli` | The `hopgraph` binary and REPL | core, capi, server |

**Layering rule**: a crate may depend only on the crates listed in its row, and every surface (Python, CLI, server) reaches the engine through `hopgraph-capi` (architecture invariant 4). Crates declare only the dependencies they actually use; `.github/scripts/check-layering` runs in CI and fails on any edge outside this table. Change the table and the script together.

The work-stealing pool lives in `hopgraph-core` rather than `hopgraph-runtime` because ingest, which may not depend on the runtime, shares it with queries and algorithms ([decision 0003](../decisions/0003-morsel-scheduler.md)).
