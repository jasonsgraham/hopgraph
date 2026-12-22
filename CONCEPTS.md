# Concepts

Shared domain vocabulary for this project — entities, named processes, and status concepts with project-specific meaning. Seeded with core domain vocabulary, then accretes as ce-compound and ce-compound-refresh process learnings; direct edits are fine. Glossary only, not a spec or catch-all.

---

## Data Model

### Node / Edge

A node is a vertex of the property graph; an edge (relationship) connects two nodes and has exactly one relationship type. Both can carry properties.

### Label

A named role of a node. A node carries zero or more labels; each label is a Roaring bitset over node physical IDs.

### Relationship Type

The name of a class of edges (e.g. `FOLLOWS`). Every relationship type is either **directed** or **undirected**, fixed when the type is created (normally at ingest).

### Undirected Relationship Type

A relationship type whose edges have no orientation. Each undirected edge is stored once (one edge ID, one property row) and appears in the adjacency of both endpoints through a single symmetric partition.

### Property

A named, typed value on a node or edge, stored as a column aligned to physical IDs. Each column is stored as one or more **segments**, each covering a contiguous physical-ID range (a node file, namespace, relationship type, or edge file); IDs outside every segment read as null.

### Feature / Feature Column

A property used as model input. A **feature column** is a property stored as a fixed-size vector per row (Arrow `FixedSizeList<float32|float64|int*>`), so a feature matrix is one column, not hundreds. "Features" is a role in ingest, not a separate storage kind.

### Logical ID / Physical ID

The **logical ID** is the user-facing identifier from the source data (integer, string, UUID, `uri`), unique within its ID namespace. The **physical ID** is the dense internal index used by topology and property columns. Physical IDs are internal: they are never reused and stay stable until a compaction renumbers them; logical IDs never change.

### ID Namespace

A scope in which logical IDs are unique. Node files share one namespace by default or declare their own (normally named after their label), so different node types can reuse the same IDs; edge files name the namespace of each endpoint.

---

## Storage

### Bundle

A HopGraph database on disk: a directory (`name.hop/`) holding a manifest, one or more generations of immutable data files, the stored ingest specs, the WAL, and the registry of attached external files.

### Temporary Database

A database with no bundle path, kept in `temp_directory` and deleted on close. `read_graph`, `hopgraph <files>`, and `hopgraph.query` use one; `save` turns it into a bundle without re-ingesting.

### Manifest / Generation

The **manifest** names the current **generation**: the complete, immutable set of data files that make up the committed base state.

### Generation Write

A bulk change committed by writing a new generation and switching the manifest atomically: ingest and append ingest (including generator output), `materialize`, `refresh`, algorithm `write` results, persisted derived relationship types and edge splits, checkpoint, and compaction. Generation writes need the read-write lock but not the WAL, so everything except checkpoint and compaction is available before transactional writes (1.0).

### Static Tier

The immutable, memory-mapped CSR topology and property columns of a generation.

### Partition

One CSR over the edges of a single relationship type in one direction (`out` or `in` for directed types, `both` for undirected types).

### Delta Tier

The in-memory MVCC storage layer for node, edge, and property versions written since the last checkpoint. Reads merge it with the Static Tier.

### Attach / Import

Two ways ingest treats property data. **Attach** leaves local columnar sources (Parquet, Arrow IPC, `.npy`, uncompressed `.npz` members) in place and reads them as virtual columns. **Import** copies values into native Arrow IPC columns inside the bundle; text, compressed `.npz` members, and remote URLs are always imported. Topology and the ID index are always built and persisted in the bundle in both cases.

### Virtual Column

A property column whose values live in an attached external file and are read lazily with projection and predicate pushdown.

### Memory Limit

The cap on memory HopGraph itself allocates (operator state, ingest buffers, algorithm working arrays, the decoded cache, the virtual-column page cache, and the buffered-I/O cache). Work beyond it spills to `temp_directory`. OS-managed mmap pages of bundle files are not counted against it.

### I/O Mode

How file data reaches memory: `mmap` (the OS pages mapped files) or `buffered` (positioned reads into an engine cache charged to the memory limit).

---

## Ingest

### Ingest Spec

The complete description of one ingest: the input files, their container and dialect, each file's role, the column-to-graph mapping, directedness, and error policy. The sniffer proposes one; the user can review and override any field. The same spec drives the Python, CLI, and Cypher surfaces.

### Role

What a file contributes to the graph: `nodes`, `edges`, `node_features`, `edge_features`, `adjacency`, or `mixed` (node and edge records in one file, told apart by a discriminator column or line prefix).

### Sniffer

The auto-detector that reads a sample of each input and proposes an ingest spec: container, compression, delimiter, quoting, header, comment prefix, column types, and likely role and column mapping.

---

## Execution

### Morsel

A unit of parallel work pushed through the operator pipeline: up to 2,048 physical IDs or about 65,000 neighbor entries, whichever is reached first, split lazily by weight so that a high-degree node's neighbor range can span several morsels ([decision 0003](decisions/0003-morsel-scheduler.md)).

### Factorized Batch

An intermediate result stored as a tree of vector groups, in which each expansion holds a parent row's neighbors as a range instead of repeating the parent per neighbor. Aggregates can run over it without enumerating rows; `Flatten` turns it into flat rows only where needed.

### Multiway Intersection

The worst-case optimal join used for cyclic patterns: a variable constrained by several bound variables is bound by intersecting their sorted neighbor lists (the `Intersect` operator).

---

## Analytics

### Projection

A view of the stored graph that an algorithm runs on: selected labels and relationship types, node and edge filter masks, an orientation, a parallel-edge aggregation, and optional derived relationship types. It never copies the stored graph. A **named projection** is registered for the session so Cypher procedures can refer to it.

### Derived Relationship Type

A relationship type built from the rows of a Cypher pattern (e.g. co-authorship from an author–paper graph) or from an edge split. It is session-scoped or persisted by a generation write.

### Algorithm Mode

How an algorithm delivers its result: `stream` (rows), `stats` (summary only), `mutate` (session column), `write` (persisted), or `estimate` (predicted memory, without running).

### Decoded Cache

A fixed-width, in-memory copy of a compressed partition, built when it fits within the memory limit so that iterative algorithms decode the partition once instead of every iteration.

### Vertex Reordering

An ingest option that renumbers physical IDs for cache locality (e.g. by degree or BFS order). Logical IDs are unaffected.

---

## Interfaces

### Setting

A named session option (e.g. `memory_limit`, `threads`, `temp_directory`, `io_mode`) set through Python, Cypher, CLI flags, or environment variables. Settings are never persisted in a bundle.

### Extension

A dynamic library built against HopGraph's extension ABI that registers readers, URL schemes, functions, procedures, or index types. 0.1 ships all features built in through the same ABI; loading extensions from disk comes after 1.0.

---

## MVCC

### CSN (Commit Sequence Number)

A monotonically increasing number assigned to a write transaction when it commits. HopGraph has a single writer, so CSNs are assigned in commit order and need no gap tracking.

### MVCC Version

A time-bounded state of a node, edge, or property value, tagged with the CSN that created it and, once deleted or overwritten, the CSN that ended it. Uncommitted versions carry no CSN and are visible only to the writer that made them.

### Snapshot

A stable database view identified by a single CSN. A version is visible to it when the version was created at or before that CSN and was not ended at or before it.

### Watermark

The latest durably committed CSN. A new snapshot takes the watermark as its CSN.

### Snapshot Diff

The comparison of the node and edge sets visible in two snapshots within the retained history. It reports entities added, removed, or modified between those views, including the prior and resulting values of changed properties.

---

## Flagged ambiguities

- "current state" vs "current snapshot": in these docs they are synonyms for the committed view at the current watermark, not the in-flight state of the writer's transaction.
- "ingest" vs "import" vs "attach": **ingest** is the whole operation (including append ingest into an existing bundle); **import** and **attach** are its two treatments of property data. Ingest always builds topology.
- "load" vs "ingest": Cypher `LOAD FROM` scans a file as rows without building a graph; it is not ingest.
- "features" vs "properties": every feature is a property. "Feature" marks intended use (model input) and usually means a feature column.
- "projection": in HopGraph a projection is a view (no copy). In Neo4j GDS the same word means an in-memory copy of the graph; comparisons in these docs name the GDS sense explicitly.
- "catalog": the schema catalog (labels, types, properties, statistics), not a GDS-style graph catalog. Named projections play that role here.
