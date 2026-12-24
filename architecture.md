# HopGraph Architecture

This is the detailed technical design behind [DESIGN.md](DESIGN.md). The build order is in [PLAN.md](PLAN.md); terms are defined in [CONCEPTS.md](CONCEPTS.md).

**Mission**: A hardware-sympathetic graph engine that treats the local filesystem as an extension of memory, so a data scientist can ingest, query, analyze, and explore billion-edge graphs on a 16 GB laptop.

**Primary workload: local graph analytics.** Messy files in; fast queries, algorithms, and exploration out; results handed to the Python data stack without a copy. Knowledge-graph and GraphRAG features (§8) are a post-1.0 track that reuses the same core.

### Architectural Pillars

| Layer | Nickname | Core Technology | Competitive Edge |
| :--- | :--- | :--- | :--- |
| Ingest | The Gate | Sniffer, ingest spec, out-of-core CSR builder | Any plain-text layout in, without a script; memory bounded |
| Topology | The Horns | Static CSR per relationship type and direction, symmetric for undirected; Delta Tier | O(1) neighbor lookup; typed traversals never touch unrelated edges |
| Properties | The Coat | Arrow columns aligned to physical IDs, scoped to label/type ID ranges; native or virtual | Zero-copy interop with Polars / pandas / NumPy / PyTorch |
| Schema | The Contract | Catalog, label bitsets, statistics | Introspectable without locking down messy data |
| Execution | The Hooves | Morsel-driven push pipeline over factorized batches; multiway intersection joins | Saturates every core; no intermediate blowup through supernodes or cyclic patterns |
| Optimizer | The Brain | Cost-based planner, vectorized kernels | Picks the cheapest entry point: label scan, ID lookup, index, or pushed-down file scan |
| ACID | The Pulse | Single-writer MVCC, WAL, tombstone bitsets, generations | Readers never block; crash-consistent |
| API | The Skin | C ABI + Arrow C Data Interface; CLI | Python-native feel; one engine behind every surface |
| Explorer | The Window | In-process HTTP server + WebGL app | See the graph without leaving the laptop |

### Design Invariants

Every component relies on these rules:

1. **ID alignment**: every column covers a contiguous physical-ID range (§1.4A). Node physical ID $i$ is row $i - start$ of every node column whose range covers $i$, and edge physical ID $j$ likewise for edge columns; an ID outside a column's range reads as null.
2. **Bounded memory**: engine allocations stay within `memory_limit` and spill beyond it. File data is paged by the OS through mmap; the engine keeps no file cache of its own in v0 (§1.3).
3. **Structure apart from payload**: topology holds IDs only. Weights and every other value live in property columns.
4. **One engine**: Python, CLI, Cypher, and the web explorer all call the same core through the same plans.
5. **No physical ID reuse between compactions**: deleted IDs stay tombstoned until compaction renumbers them, so virtual-column alignment and snapshot visibility can't be broken by slot reuse.

---

## 1. Storage: "Zero-Copy Unified Layout" (ZUL)

Most databases use a proprietary format that requires a full import of everything. HopGraph builds only what a graph needs (topology and an ID index) and stores properties as Arrow, either inside the bundle or in place in the user's columnar files.

### 1.0 The Bundle

A database is a directory, `name.hop/`. The byte-level layout, the commit protocol, and the locking rules are in [specs/bundle-format.md](specs/bundle-format.md).

| Entry | Contents |
| :--- | :--- |
| `MANIFEST` | Two fixed-size commit slots, each naming a generation with its format version, a commit counter, and the checksum of that generation's `manifest.json`. A commit overwrites the non-current slot in place; the valid slot with the higher counter is current |
| `gen-N/manifest.json` | The generation's complete file list, with each file's size and checksum, its physical ID widths, and the operation that wrote it |
| `gen-N/topology/` | One set of files per partition: directory (offsets or sparse directory), encoded neighbors, optional edge IDs |
| `gen-N/nodes/`, `gen-N/edges/` | Native property columns as uncompressed Arrow IPC files, one per column segment |
| `gen-N/ids/` | Logical→physical index and physical→logical column per namespace (§1.2) |
| `gen-N/catalog.json`, `gen-N/stats.arrow` | Catalog (§1.5) and planner statistics |
| `gen-N/labels/`, `gen-N/tombstones/` | One Roaring bitset per label; tombstone bitsets |
| `gen-N/attached.json` | Registry of external files: path, size, modification time, and a fingerprint. It belongs to the generation, so attach changes and `refresh` commit atomically with it |
| `gen-N/specs/` | Every ingest spec applied so far, in order, with the fingerprints of its input files. Each new generation references the earlier specs and adds its own; `rebuild` uses them (§6.7) |
| `wal/` | Write-ahead log segments since the generation's checkpoint (§5) |
| `tmp/` | Spill files of read-write sessions, one subdirectory per session (§6.5). Outside every generation |
| `rejects/` | Rejected input rows, `rejects/gen-N/<input>.csv` (§2.6). Outside every generation |
| `LOCK` | Advisory writer lock and the holder's PID, program, host, and start time |

File names inside a generation use only lowercase ASCII, digits, `-`, and `.`; labels, types, namespaces, and properties appear as catalog IDs, so any name works on case-insensitive filesystems and on Windows. Binary topology and ID-index files start with a 64-byte header, and every data section starts at a multiple of 64 bytes.

- **Generations**: Every bulk change writes the new files of a new generation into `gen-N/`, writes its `manifest.json`, which references unchanged files where they already are in older `gen-M/` directories (never copied or hard-linked, so exFAT and FAT32 work), and then commits by overwriting the non-current `MANIFEST` slot. Bulk changes are:
  - ingest and append ingest (§2.5), including generator output written into a bundle (§4.7);
  - `materialize` (§1.4C) and `refresh` (attached-file safety, below);
  - algorithm `write` results (§4.2) and persisted derived relationship types and edge splits (§4.4);
  - checkpoint and compaction (§5.5).

  A generation write needs the writer lock but not the WAL, so everything except checkpoint and compaction is available from 0.1. A crash at any point leaves the old generation current, and a torn slot write is detected by the slot's checksum. Readers that opened the old generation keep it until they close.
- **Pins and reclamation**: A process pins each generation it reads with a shared advisory lock on that generation's `manifest.json`. Only the writer deletes files: after each commit it takes an exclusive lock on each older manifest it can, and deletes every file that neither the current generation nor a pinned one references. Reclamation is therefore per file, not per directory. On Windows a mapped file can't be deleted, so deletion is retried by later reclamations.
- **Attached-file safety**: On open, every attached file's size, modification time, and fingerprint are checked. A changed file makes its virtual columns unavailable, with an error that names the file and suggests `refresh` (re-validate the file and rebuild what depends on it).
- **Locking**: At most one read-write process, plus any number of read-only processes at the same time, each pinning the generation it opened. When another process holds the writer lock, a read-write open fails with an error naming that process (PID, program, host) and suggesting `read_only=True`, or starting the explorer from the holding session (`db.ui()`). The OS releases the lock when a process exits, so a crash never leaves a bundle locked.
- **Integrity**: Each generation manifest stores an XXH3-128 checksum per file, and an attached file's fingerprint is the XXH3-128 of its size and first and last MiB. Open verifies only the root slots and the manifest (keeping instant open); `hopgraph verify` checks every file, and checkpoint verifies the files it writes. Pages are not checksummed on each access, because mmap offers no hook for that.
- **Filesystems**: Local filesystems (APFS, ext4, XFS, Btrfs, ZFS, NTFS, ReFS, exFAT, FAT32) are supported. Network filesystems are read-only, because advisory locks and mmap coherence are unreliable across clients. FAT32's 4 GiB file limit fails large columns with `file_too_large`.
- **Versioning**: The format version in each slot and manifest gates compatibility. Before 1.0 there is no stability promise, and `dump`/`restore` and `rebuild` (§6.7) carry data across versions. From 1.0 onward an older-format bundle is upgraded by `hopgraph migrate`.

### 1.1 The Topology Store: "Dual-State" CSR

The topology is the skeleton of the graph: the machinery that traverses millions of relationships per second without pointer chasing. It resolves the conflict between **read speed** (static, packed data) and **write flexibility** (mutable data) with a Static Tier and a Delta Tier.

#### A. Static Tier ("Persistent Horns")

The bulk of the graph lives here, memory-mapped from the current generation: the graph doesn't "load"; it appears in the address space.

**Partitions.** The Static Tier is a set of CSR partitions, one per relationship type and direction:

- A **directed** type has an `out` partition (by source) and an `in` partition (by target).
- An **undirected** type has a single `both` partition. Each edge $\{u, v\}$ appears in $u$'s list and $v$'s list with the same edge ID, and a self-loop appears once. The edge has one property row, but neighbor scans from either endpoint stay O(1).

Each partition holds:

1. **Directory**: a dense `offsets` array of $V+1$ entries, or, for rare types where that array would outweigh the edges, a **sparse directory** (sorted source IDs with offsets, binary-searched).
2. **Neighbors**: the neighbor physical IDs of each node, sorted and encoded (below).
3. **Edge IDs** (only when needed): the edge physical ID of each entry, aligned with the neighbors.

A typed pattern (`-[:produces|consumes]->`) opens only the named partitions; an untyped pattern is the union of all of them. Each partition is stored in the bundle with its relationship type and direction, so typed traversal works straight from mmap.

**Edge ID space.** Edge physical IDs are global across relationship types. Imported edges of type $t$ get a contiguous range $[base_t, base_t + E_t)$ in `out` order. An attached edge file $f$ gets $[base_f, base_f + rows_f)$, with edge ID $= base_f$ + file row whatever the row's type. Append ingest gives the new edges of an existing type a further range at the end of the space, so existing edge IDs never change (§2.5). Each edge column covers the range of the type, append batch, or file that defines it (§1.4A).

**When edge IDs are stored.** The edge IDs array would otherwise roughly double topology size:

| Case | Edge IDs stored |
| :--- | :--- |
| Type has no edge properties (typical plain edge list) | None. For a directed type, an `out` entry's edge ID is implicit: $base_t$ + position. Until the arrays exist, Delta-Tier deletions of the type are keyed by (source, target). The first generation write after the type gains edge properties or deletions writes the arrays the rows below require; an undirected type numbers its edges in canonical $u \le v$ order |
| Directed type, edge properties imported | `in` partition only; `out` IDs stay implicit |
| Undirected type with edge properties, any type loaded from an attached edge file, or any type extended by append ingest | Every partition |

**Neighbor encoding.** Each partition's neighbor file uses one of two encodings, chosen per file ([decision 0009](decisions/0009-topology-encoding.md); byte layouts in [specs/bundle-format.md](specs/bundle-format.md#binary-files)):

- **`fixed`** (the default `topology_encoding`): the sorted neighbor IDs at the bundle's ID width, GAPBS's layout. The "check edge" operation (§3.1) binary-searches the node's list.
- **`compressed`**, for topologies that approach `memory_limit`: the entry stream is cut into blocks of 128 entries, so low-degree nodes share blocks. Each entry is stored as a gap: the first entry of a node's list as `zigzag(v − u)` relative to its source node `u` (so a list can start mid-block), later entries as the difference from the previous one. Gaps are bit-packed at the block's width in four interleaved lanes of ID-width words, which SIMD unpacks directly. Each 16-byte block header records the block's first absolute neighbor ID, its word offset, and its bit width.
  - Example: node 0 connects to `[100, 102, 105]` and node 1 to `[3, 7]`. One block holds the gaps `0` (the header stores 100), `2`, `3`, `4` (`zigzag(3 − 1)`), `4`, padded with zeros, at 3 bits each.
  - Sequential scans decode whole blocks; "check edge" binary-searches the block headers, then decodes one block.
  - A writer asked for `compressed` writes a partition `fixed` when compression would not make it smaller (§4.5).
- **Edge IDs** aren't sorted, so they are a plain array at the bundle's edge-ID width, aligned with the neighbors.

**Integer width.** Each bundle uses u32 node IDs when the node count fits and u64 otherwise, and does the same for edge IDs. Kernels are generic over the width, so one binary serves both.

#### B. Delta Tier ("Delta Buffer")

Writes after ingest (§5) don't rebuild the Static Tier.

- **Structure**: An in-memory, copy-on-write adjacency list, partitioned exactly like the Static Tier (`out`/`in` or `both`).
- **MVCC versions**: Each Delta entry carries the CSN that created it and, once deleted, the CSN that ended it (§5.1).
- **Unified read**: A traversal scans the Static partition and the Delta partition of the same type and direction together, filtered by the snapshot and the edge tombstones.
- **Concurrency**: The single writer appends; readers traverse immutable versions. Old versions are reclaimed by epoch once no snapshot can see them.

#### C. Checkpoint

A background task folds the Delta Tier into a new generation's Static partitions (§5.5), keeping neighbor lookup O(1) and the Delta Tier small.

### 1.2 ID Management

Traversal uses **physical IDs** (dense array indexes); users see **logical IDs** (an integer, a string, a UUID, a `uri`).

- **Assignment**: Each node file gets a contiguous physical-ID range in file order (multiple files are concatenated in sorted path order), so row $r$ of an attached node file is physical ID $base_f + r$. The file's fixed label and its columns cover exactly that range (invariant 1). Endpoints that appear only in edge or adjacency files (**implicit nodes**) get IDs after all node-file rows, as one more range per namespace, ordered by logical ID (integers numerically, strings by UTF-8 bytes) so the numbering doesn't depend on the thread count. Edge IDs follow §1.1.
- **ID namespaces**: Logical IDs are unique within a namespace. By default all node files share one namespace. A node file can declare its own, normally named after its label, so `Paper 0` and `Author 0` are different nodes, as with Kùzu's per-table primary keys. Edge files name the namespace of each endpoint (§2.1), and the ID index is keyed by (namespace, logical ID). Each namespace has four options in the ingest spec ([specs/ingest-spec.md](specs/ingest-spec.md#namespaces)): `id_type` (`int64`, `uint64`, or `string`), `id_property` (the property name queries use for the logical ID), `implicit_label` (the label of implicit nodes and the default label of the namespace's node files: `Node` for the default namespace, the namespace's name otherwise, or none), and `dense_ids` (`auto`, or `off` to always build the dictionary).
- **Dense-integer fast path**: When a namespace's logical IDs are non-negative integers and the largest is at most twice the distinct count (common for edge lists numbered `0..N`), the physical ID is the namespace's range start plus the logical ID. Unused IDs are excluded by an "absent" bitset that works like a tombstone, and no dictionary is built. File-order assignment then does not apply: an attached node file keeps invariant 1 only if its IDs are consecutive (row $r$ has ID $first + r$), which ingest checks. Otherwise that file's properties are imported (scattered into ID order).
- **Reordering** (ingest option `reorder`, §4.5): Ingest may renumber the nodes of a namespace for cache locality (e.g. by degree or BFS order) instead of using file order. It is available only when no attached node file pins positions; it disables the identity mapping of the dense-integer fast path, which then persists a compact `logical_of` array.
- **Dictionary path**: Otherwise ingest builds the dictionary out of core (§2.5). The bundle persists:
  - `logical_of`: an Arrow column, physical→logical (O(1) by offset).
  - `physical_of`: a memory-mapped on-disk hash table, logical→physical, opened without loading it into RAM. It uses linear probing over (tag, physical ID) slots hashed with XXH3-64; keys aren't stored, and a tag hit is confirmed through `logical_of`.
- **Stability**: A deleted node is tombstoned; its physical ID isn't reused (invariant 5). Compaction (§5.5) can renumber native data densely and rewrites the ID index; attached rows keep their IDs.
- **Exposure**: Results carry logical IDs by default. In Cypher, the logical ID is the namespace's `id_property` (default: the node file's ID column name, else `id`). An equality on it within one namespace plans as `IdLookup`; for example, in `(p:Paper {id: 42})` the label `Paper` names the namespace. Physical IDs are available for advanced use (e.g. building tensors) and are documented as valid only until the next compaction.
- **Dense IDs**: Node and edge physical IDs are both dense, so visited sets, parent arrays, labels, and tombstones are plain bitsets and arrays.

### 1.3 I/O and the Memory Budget

By default HopGraph runs no buffer pool for its own files; it hands paging to the OS kernel through mmap and steers it with access hints ([decision 0008](decisions/0008-io-mode.md)).

- **Demand paging**: For a 50 GB bundle queried only for "Users in New York", the OS loads only the pages of the partitions and columns involved.
- **Instant open**: Opening maps files and reads the manifest and catalog; nothing is deserialized.
- **Memory pressure**: Mapped bundle files are read-only, so the OS drops their pages without writing them back.
- **Prefetch hints**: Sequential algorithm scans use `madvise`-style hints (or the platform's equivalent) for read-ahead; random traversals hint random access.
- **Memory limit**: `memory_limit` (default 75% of available memory, §6.5) caps engine allocations: hash tables, sort buffers, ingest buffers, algorithm working arrays, the decoded-topology cache (§4.5), and the virtual-column page cache (§1.4C). Operators that can exceed it spill to `temp_directory` (§6.5): inside the bundle for read-write opens, and the OS temp dir for read-only opens and temporary databases. An operation that can't spill fails with an error that names the setting, never with a crash from running out of memory.
- **I/O mode** (`io_mode` setting, [decision 0008](decisions/0008-io-mode.md)): `mmap`, the only mode in v0, maps bundle and attached files. The M0 I/O study (bench/studies/io-mode.md) found that the costs which motivate a buffer pool of the engine's own come from synchronous faults and read-around, not from mapping, so the mmap path carries rules instead of a second mode:
  - **Random access** (neighbor lists, feature columns) maps with `MADV_RANDOM` or the platform's equivalent, and asks for a whole k-hop frontier or row batch with `MADV_WILLNEED` before reading it. Without these hints Linux read random rows 21× slower.
  - **A sequential scan of a file larger than free memory** uses positioned reads with read-ahead through the same page cache, 1.8–3.3× faster than faulting it in. Scans that fit read through the map.
  - The operator chooses by its access pattern; no runtime measurement picks the path. The VFS (§10) hides both paths from every layer above it.
  - `buffered` (direct I/O into an engine cache) and io_uring are not in v0: neither won on macOS or Linux, and `buffered` held 4–8 GiB. They stay candidates for a many-core NVMe machine. Windows is not yet measured; it can change how the hints are given, not the default.

**Topology specs**

| Feature | Design Decision |
| :--- | :--- |
| Integer width | u32 or u64 per bundle, chosen at ingest; one binary handles both |
| Concurrency | Lock-free snapshot reads; single writer |
| Integrity | Per-file checksums in the manifest; full verification on demand and at checkpoint |
| Alignment | All arrays 64-byte aligned to match CPU cache lines |
| Partitioning | `out` + `in` per directed type, `both` per undirected type; sparse directory for rare types |
| Encoding | `fixed` by default; `compressed` (blocked delta + bit-packing with skip headers, fixed-width fallback per partition) as an option ([decision 0009](decisions/0009-topology-encoding.md)) |

### 1.4 The Property Store

The Property Store holds names, timestamps, metadata, and features. Traditional graph databases store properties near the node (in a linked list or a row), so finding all Persons over 30 means hopping through every node's memory to read `age`. HopGraph is a pure columnar engine built for **scan-then-traverse** workflows.

#### A. The Implicit Join

The Property Store and the Topology Store share the physical ID space (invariant 1).

- **No join keys**: There is no node ID column inside the properties.
- **Column ranges**: Each column covers a contiguous physical-ID range $[start, end)$: the range of the node file, namespace, relationship type, or edge file that defines it. A property defined by several files is stored as one segment per range, and lookup resolves the segment once per morsel. A graph with dozens of labels and disjoint property sets therefore stores no long runs of nulls, the problem one-table-per-label engines such as Kùzu avoid by construction. An ID outside every segment reads as null.
- **Positional mapping**: The node at physical ID 42 has its `name` at row $42 - start$ of the `name` segment covering 42; edge 7's `weight` is row $7 - start$ of its segment.
- **Result**: For native and other uncompressed columns, property access is a range check and one offset calculation, `base_ptr + (id - start) * element_size`: O(1) with no hash join. Virtual Parquet columns are the exception (§1.4C).

#### B. Native Columns: Arrow IPC

Native columns are uncompressed Arrow IPC files inside the bundle.

- **Zero-copy interop**: A query result references Arrow buffers that Polars, pandas, NumPy, and PyTorch can wrap without a copy.
- **SIMD native**: Arrow's layout suits vector instructions (AVX-512, NEON).
- **Validity bitmaps**: Nulls are 0 bits in a dense bitmap, and `null_count` is computed when a column is written.
- **No block compression**: Compressed columns can't be addressed by offset, so native columns stay uncompressed. Integers are stored at the narrowest width that holds the column's values (chosen at ingest), and strings use the Arrow string-view layout so short strings avoid a pointer dereference.
- **Types**: integers, floats, boolean, date, timestamp (with or without time zone), duration, decimal, string, dictionary-encoded string (for categoricals, label columns, and type columns; the sniffer proposes it for low-cardinality strings), `List<T>`, `Struct`, and `FixedSizeList<T, d>` feature columns. Every type is addressable by offset, so the implicit join holds.

#### C. Virtual Columns (Attached Data)

Columnar sources can stay where they are. The ingest spec chooses `attach` (default for columnar inputs) or `import` per file (§2.7).

| Source | Random access by physical ID | Scans |
| :--- | :--- | :--- |
| Arrow IPC / Feather (uncompressed) | Zero-copy mmap, O(1) | Zero-copy |
| NumPy `.npy` | Zero-copy mmap, O(1) (fixed-size rows) | Zero-copy |
| Parquet | Decodes the page that holds the row, through a page cache bounded by `memory_limit` | Streaming with pushdown |
| Compressed Arrow IPC | Decodes the record batch, cached the same way | Streaming |
| NumPy `.npz`, stored (uncompressed) members | Zero-copy mmap at the member's offset, O(1) | Zero-copy |

**Knowledge-lake pushdown for scans** (Parquet):

- **Projection pushdown**: Only the columns the plan references are read.
- **Predicate pushdown**: Row-group statistics (min/max) and page indexes skip row groups that can't match. Residual predicates run as vectorized filters on the decoded chunk.
- **`LIMIT` pushdown**: Without an ordering requirement, the scan stops once the limit is satisfied.
- **Streaming**: Scans decode one row group at a time into morsels. Whole files are never materialized or cached before filtering.

Random property fetches after a traversal are the weak spot of Parquet. The planner prices them (§3.2). The catalog tracks fetch counts per virtual column, and `materialize` (§6.2) imports a hot column into a native one with a generation write (§1.0).

#### D. Feature Columns

Model features are stored as one feature column per matrix: `FixedSizeList<T, d>`, where `T` is float32, float64, or an integer type.

- A wide text feature file (`f0 … f127`) is packed into one column at import. Single-column access is still available through the same column.
- `.npy` feature matrices and stored `.npz` members attach directly as virtual feature columns, which works even when they are larger than RAM. Compressed `.npz` members (NumPy's `savez_compressed`) can't be addressed by offset, so they are imported once by streaming decompression. OGB ships ogbn-papers100M's 111M × 128 float32 features (≈ 57 GB) that way, so the first ingest writes a native feature column and later opens are zero-copy.
- Export to NumPy and PyTorch hands over the buffer without a copy (§6.3).

#### E. SIMD-Accelerated Filtering (Vectorized Push)

Consider `MATCH (n:User) WHERE n.age > 21 AND n.city = 'Austin'`:

1. **Label selection**: The `User` label bitset (§1.5) is the starting selection.
2. **Bitmask generation**: HopGraph scans the `age` column with SIMD, restricted to the selection, producing a selection vector of IDs where `age > 21`. On a Parquet virtual column this is a pushed-down scan.
3. **Bitmask refinement**: It scans `city` only for IDs still selected. With a secondary index on `city` (§1.6), this step becomes an index lookup intersected with the selection.
4. **Traversal handoff**: The final selection goes to the Topology Store, so traversal starts only from nodes that passed the filter.

#### F. Messy Data and Schema Evolution

- **Typed columns**: Ingest infers Arrow types per column (§2.3). Integer columns take the narrowest width that holds every value; when later rows need it, an integer column widens to `float64`, and other mixed values fall back to string, with a warning that names the column.
- **Overflow JSON** (writes, from 1.0): Properties written with keys outside the typed columns go into a per-store binary JSON column, so schema-less writes don't break columnar alignment.
- **Hardening**: An overflow key or string column can be promoted to a typed column at the next checkpoint: start like a DataFrame, harden like a database.

#### G. Property Writes on Virtual Columns

Attached files are never modified. A write to a virtual column goes to the Delta Tier. At checkpoint it becomes a persisted **patch** (a sparse map from physical ID to value), and once patches cover a configurable share of the column, the column is materialized natively instead.

**Property Store specs**

| Feature | Design Detail |
| :--- | :--- |
| Memory access | mmap (§1.3) for native, Arrow IPC, `.npy`, and stored `.npz` columns; bounded page cache for Parquet |
| Compression | None for native columns (narrow integer widths instead); external files keep their own compression |
| Update pattern | Delta Tier versions → checkpoint into new native columns or patches |
| String storage | Arrow string-view layout; dictionary encoding for categoricals |
| Edge properties | Arrow columns indexed by edge physical ID |
| Features | `FixedSizeList` feature columns |
| Column scope | One segment per contiguous ID range (file, namespace, or relationship type) |

Keeping the Horns (topology) apart from the Coat (properties) means PageRank never touches the Property Store, and "average revenue per user" never touches the topology.

### 1.5 The Catalog: "Schema-ish" Contracts

Tools (the web explorer, query builders, notebooks) discover a graph through its schema, but real data is messy. HopGraph infers the schema and adds constraints only where asked.

- **Inference on ingest**: Labels, relationship types (with directedness and observed endpoint labels), property keys, and Arrow types are inferred from the ingest spec and the data, then registered in the catalog.
- **Live introspection**: `db.schema.*` procedures (and Python's `db.schema`) report labels, relationship types, endpoint labels, property keys, types, null counts, and cardinalities for the current snapshot.
- **Multi-label nodes**: A node carries zero or more labels. Labels come from the ingest spec (a fixed label per file, or a label column, which may be list-valued). `(n:Person:Employee)` is a bitset intersection.
- **Default names**: When the input names nothing (a bare edge list), nodes get the label `Node` and edges get a relationship type derived from the file name, which can be overridden.
- **Statistics**: Node counts per label; edge counts, degree histograms, and reciprocity per relationship type; and per-column min/max, null count, and distinct-count sketches. All of these are gathered during ingest at no extra pass.
- **Optional constraints** (1.0): Uniqueness and existence constraints per label/property are enforced by the writer before the WAL append (§5.2). Uniqueness is backed by a secondary index.
- **Relationship phrasing** (knowledge-graph track, §8.3): Direct and inverse natural-language phrases per relationship type.

### 1.6 Secondary Indexes (1.0)

Logical-ID lookups always use the ID index (§1.2). Equality predicates on other properties, uniqueness constraints, and `MERGE` lookups use secondary indexes:

- **Hash index**: Maps a property value to a Roaring set of physical IDs.
- **MVCC-aware**: New entries live in the Delta Tier with their CSNs, so a lookup returns exactly the IDs visible to the reader's snapshot. Checkpoint folds them into the persisted index.
- **DDL**: `CREATE INDEX` builds a real index.

### 1.7 Low-Level Data Structures

The pseudocode is language-neutral.

#### A. Static Tier

```pseudocode
Direction = Out | In | Both            # Both = symmetric partition of an undirected type

CsrPartition {
    rel_type: RelTypeId
    direction: Direction
    # Dense: offsets[i] = start of node i's entries. Sparse: sorted (source_id, offset) pairs.
    directory: DenseOffsets(MemSlice) | Sparse(MemSlice)
    neighbors: Fixed(MemSlice) | Compressed(headers: MemSlice, words: MemSlice)   # §1.1, per file
    edge_ids: Option<MemSlice>         # present only when required (§1.1)
}

StaticTopology {
    partitions: map<(RelTypeId, Direction), CsrPartition>   # memory-mapped
}
```

#### B. Delta Tier

```pseudocode
DeltaTopology {
    # Per relationship type and direction: source physical ID -> list of (target, edge_id, created_csn, ended_csn)
    adjacency: map<(RelTypeId, Direction), map<PhysicalId, list<DeltaEdge>>>
}
```

#### C. The Unified View

The query engine never talks to Static or Delta directly; it talks to a view that merges them for one snapshot.

```pseudocode
TopologyView {
    static_part: StaticTopology
    delta_part: DeltaTopology
    edge_tombstones: RoaringBitmap   # keyed by edge physical ID
    snapshot: Snapshot
}

def get_neighbors(view, node_id, rel_types, direction) -> Iterator<(PhysicalId, EdgeId)>:
    for t in rel_types:   # untyped pattern = all types
        d = Both if t.undirected else direction
        s = view.static_part.partition(t, d).neighbors(node_id)
        r = view.delta_part.neighbors(t, d, node_id).visible_to(view.snapshot)
        yield from chain(s, r).filter(|(_, edge_id)| !view.edge_tombstones.contains(edge_id))
```

Tombstones are keyed by edge ID, not neighbor ID: deleting one `KNOWS` edge must not hide a `WORKS_WITH` edge to the same neighbor. Types stored without edge IDs key their Delta-Tier deletions by (source, target) until a checkpoint assigns edge IDs (§1.1).

#### D. Property Store

```pseudocode
ColumnSource {
    Native(MemSlice)              # uncompressed Arrow IPC in the bundle
    Virtual {                     # attached Arrow IPC / .npy / stored .npz member / Parquet
        file: AttachedFileId      # path + fingerprint in the attached registry
        column_index: int
        row_groups: list<RowGroupMeta>   # Parquet statistics for pushdown
    }
    InMem(Vector)                 # mutate-mode results and session data
}

Column {
    name: String
    data_type: ArrowDataType      # includes FixedSizeList for feature columns
    range: IdRange                # [start, end) of the physical IDs this segment covers
    source: ColumnSource
    patch: Option<SparsePatch>    # persisted writes over a Virtual column
    validity_bitmap: Option<Bitmap>
}

PropertyStore {                   # one for nodes, one for edges
    columns: map<String, list<Column>>   # one segment per covered ID range
    row_count: int
    overflow: Option<Column>      # binary JSON for unhardened keys (1.0)
}
```

#### E. Catalog, Labels, and Indexes

```pseudocode
Catalog {
    labels: map<LabelId, LabelInfo>                 # name, property keys, constraints
    rel_types: map<RelTypeId, RelTypeInfo>          # name, directed flag, endpoint labels, phrasing
    label_sets: map<LabelId, RoaringBitmap>         # node physical IDs per label
    namespaces: map<NamespaceId, NamespaceInfo>     # name, physical-ID ranges, ID-index files (§1.2)
    indexes: map<(LabelId, PropertyKey), HashIndex>
    stats: Statistics
}

HashIndex {
    persisted: map<Value, RoaringBitmap>
    delta: map<Value, list<(PhysicalId, created_csn, ended_csn)>>
}
```

#### F. The Glue: Physical ID Alignment

Invariant 1 enables **vectorized lateral access**: when the engine finds a neighbor, it doesn't look up the properties; it computes a memory offset.

```pseudocode
# How HopGraph avoids the "Join Tax"
(target_id, edge_id) = topology.get_neighbor(current_node, rel_type)
age = age_column.segment_for(target_id)          # resolved once per morsel in practice
target_age = age ? load(age.base_ptr + (target_id - age.range.start)) : null
w = weight_column.segment_for(edge_id)
edge_weight = load(w.base_ptr + (edge_id - w.range.start))
```

**Summary of data flow**

1. Topology provides a stream of `(neighbor, edge)` physical IDs.
2. The Property Store provides values by indexing Arrow arrays with those IDs.
3. The OS manages the mmap pages, so only the hot parts of the graph occupy physical RAM.
4. When the query is done, the Arrow buffers go to Python without a copy.

---

## 2. Ingest: "The Gate"

Ingest turns files into a bundle generation. It is the first thing every user touches, so it must handle messy input without a script, keep memory bounded, and show its interpretation before committing to it.

### 2.1 Roles and Layouts

Every input file has one role. Any combination of roles is valid as long as some file defines edges (an `edges`, `adjacency`, or `mixed` file) or the user asks for a node-only graph.

| Role | Layout | Key | Example |
| :--- | :--- | :--- | :--- |
| `edges` | One edge per row: source, target, optional type and properties; or a NumPy `edge_index` array (2×E or E×2) | Source/target columns (by name or position), or rows of `edge_index` | SNAP `soc-LiveJournal1.txt`; `edges.csv` with `src,dst,weight`; `edge_index` in OGB's `data.npz` |
| `adjacency` | One node per line followed by its neighbors | First token is the node; the rest are neighbors | `1 2 5 9` |
| `nodes` | One node per row: ID, optional labels and properties | ID column | `users.csv` with `id,name,age` |
| `node_features` | Features per node | ID column, or positional (row $i$ = $i$-th node in node order) | OGB `node-feat.csv.gz`; `features.npy` |
| `edge_features` | Features per edge | Edge ID column, (source, target) pair, or positional (row $i$ = $i$-th edge of the edges file) | `edge_attr.csv` |
| `mixed` | Node and edge records in one file | Discriminator column value or line prefix (e.g. `v` / `e`) | `v 1 Person` / `e 1 2 KNOWS` |

The combined forms the requirements name ("edges with features", "nodes with features") are `edges` or `nodes` files with extra columns. Each extra column becomes a property, and a configurable group of columns can be packed into one feature column (§1.4D).

**Column mapping** in the spec (every field, default, and sniffing rule is in [specs/ingest-spec.md](specs/ingest-spec.md)):

- `source` / `target` / `id`: column name or position.
- `id_namespace`: the namespace of a node file's IDs (default: the shared namespace); `source_namespace` / `target_namespace` for edge files (§1.2).
- `type`: a fixed relationship type for the file, or a column holding it (one file can populate many partitions).
- `label`: a fixed label, or a column (list-valued with a separator).
- `edge_id`: a column of logical edge IDs, used to match edge features.
- `properties`: include/exclude lists, renames, type overrides, feature-column packing.
- `on_missing_endpoint`: `create` (default; counted and reported), `skip`, or `fail`. Applies when node files are given and an edge refers to an unknown ID.
- Feature files have a `key`: node features by logical ID (`id`), by row of a node file (`row_of`), or by position in a dense integer namespace (`logical_id`); edge features by `edge_id`, by (source, target) `endpoints`, or by row of an edge file (`row_of`). `on_missing_key` is `fail` (default) or `skip`.

**Per relationship type**, in the spec's `relationship_types` (the Python `directed=` and CLI `--undirected` shorthands set them for every type an ingest produces):

- `directed`: default `true` (§2.4).
- `duplicates`: `keep` (default; multigraph) or `dedupe`. For undirected types, `dedupe` also collapses reciprocal pairs ($u\to v$ and $v\to u$ are one edge).

**Spec-level options**: `reorder` (`none`, `degree`, `bfs`; default `none`, [decision 0010](decisions/0010-reorder.md)) and `topology_encoding` (`fixed` or `compressed`; default `fixed`, [decision 0009](decisions/0009-topology-encoding.md)) (§4.5); `id_width` (`auto`, `u32`, `u64`; fixed by a bundle's first ingest); `on_error` and `rejects_directory` (§2.6); `allow_node_only` (permit a spec with no edge-defining file).

### 2.2 Containers and Dialects

| Container | Notes |
| :--- | :--- |
| Delimited text | Any single-byte delimiter or runs of whitespace; quote and escape characters; optional header; comment prefixes (`#`, `%`, or custom); configurable null tokens; UTF-8 (with BOM detection) |
| JSON Lines | One object per line; nested fields addressed by path. Parsed simdjson-style: SIMD structural indexing of fixed-size batches on one thread overlaps with field extraction on others, and extraction is on demand, decoding only the fields the spec or a `LOAD FROM` projection references. M1 chooses between an existing Rust SIMD JSON parser and HopGraph's own structural indexer |
| Parquet | Attached by default; pushdown (§1.4C) |
| Arrow IPC / Feather | Attached by default; zero-copy when uncompressed |
| NumPy `.npy` / `.npz` | Feature matrices (`node_features`, `edge_features`, positional) and `edge_index` arrays; `.npz` members addressed by name. `.npy` files and stored `.npz` members are attached by default; compressed members are imported |
| In-memory | Arrow tables and streams (Arrow PyCapsule interface), Polars and pandas DataFrames, NumPy arrays (including memory-mapped ones) via Python |
| Compression | gzip and zstd detected by magic bytes and decompressed while streaming |
| Multiple files | Globs or directories of same-role, same-schema files, read in sorted path order |
| Remote | `http(s)://`, `s3://`, `gs://`, `az://`, and `hf://` URLs for any container above. Credentials come from each provider's standard environment and config chain; Parquet footers and row groups are fetched with range requests. Always imported (§2.7). The client is object_store, with a HopGraph layer for AWS profiles and SSO, Hugging Face, and glob listing ([decision 0006](decisions/0006-remote-io-client.md)) |
| Kùzu / LadybugDB export | A directory written by Kùzu's `EXPORT DATABASE` (`schema.cypher`, `copy.cypher`, CSV or Parquet data) is translated into an ingest spec. Node tables become labels with their own ID namespace and their primary key as the ID column (a uniqueness constraint from 1.0). REL tables become relationship types with their FROM/TO endpoint labels, and each `COPY` statement becomes a file entry. Targets the Kùzu 0.11 export format; LadybugDB is covered while its export stays compatible |

Matrix Market, METIS, GraphML, GML, GEXF, and Pajek import belong to the post-1.0 format track (PLAN.md). GEXF and GraphML **export** is in 0.1.

### 2.3 The Sniffer

The sniffer reads a sample of each file (the head plus evenly spaced chunks; never a full pass) and proposes an ingest spec:

1. **Container and compression** from magic bytes and extension.
2. **Dialect**: candidate delimiters (including whitespace runs) are scored by how consistent the column counts are across sample lines; quote/escape characters, comment prefixes, and blank-line handling are detected the same way.
3. **Header**: present if the first row's types differ from the body's (e.g. strings over integers).
4. **Types** per column: integer (narrowest width), float, boolean, date, timestamp with or without time zone (common formats and ISO 8601 offsets), or string. Low-cardinality strings are proposed as dictionary-encoded; list, decimal, and struct types are available by override. Columns consistent with a numeric run (`f0..fN`, or many float columns) are proposed for packing as a feature column.
5. **Role and mapping**:
   - Header names like `src`/`source`/`from`/`u` and `dst`/`target`/`to`/`v` → `edges` (the full name lists are in [specs/ingest-spec.md](specs/ingest-spec.md#sniffer)).
   - `id`/`node_id` with other columns → `nodes`.
   - Exactly two (or three, with a numeric third) integer columns and no header → `edges` (third column `weight`).
   - A variable token count per line with integer tokens → `adjacency`.
   - A low-cardinality first column whose values split rows into two schemas → `mixed`.
   - A file with the same row count as a node or edge file and no key column → positional features.

The proposed spec is shown in a readable form (`hopgraph sniff`, `db.sniff()`, and the web explorer's ingest screen) and can be edited. Low-confidence guesses are flagged so they aren't silently applied: the default is to fail with a message naming the ambiguity and the override that resolves it. Directedness can't be sniffed; ingest measures reciprocity instead and reports it (e.g. "99.8% of edges have a reverse edge; consider `directed=false`").

### 2.4 Directed and Undirected Graphs

- **Storage**: §1.1 (`out` + `in` partitions vs. one symmetric `both` partition).
- **Edge count**: An undirected edge counts once (one edge ID, one property row) in counts, statistics, and exports.
- **Input orientation**: An undirected edge may appear as $u\ v$ or $v\ u$. With `duplicates: dedupe`, both forms collapse into one edge.
- **Self-loops**: Stored once. Degree follows the NetworkX convention (a self-loop adds 2 to the degree of an undirected node), so algorithm results can be checked against NetworkX.
- **Query semantics** (§3.5): `-[:T]-` matches every edge of an undirected type once from each endpoint; arrow patterns on an undirected type match either orientation, and the planner emits a notice.
- **Algorithms** (§4): Undirected partitions are used as-is. On directed types, direction-ignoring algorithms (WCC, Louvain, triangle count) read `out` ∪ `in`.
- **Mixed graphs**: A bundle may contain directed and undirected types side by side.

### 2.5 The Ingest Pipeline

Ingest is a streaming, parallel, out-of-core pipeline whose peak memory depends on `memory_limit`, not on input size.

```mermaid
flowchart LR
  P[Parallel parse: byte-range chunks → Arrow batches] --> R[ID resolution]
  R --> B[Radix-bucket edges by source range, spill to disk]
  B --> C[Per-bucket sort + encode → CSR partition files]
  P --> W[Property and feature columns → Arrow IPC files]
  C --> M[Catalog + stats → write MANIFEST]
  W --> M
```

1. **Parallel parse** (techniques from simdjson, its CSV sibling simdcsv, and the parallel CSV-loading literature):
   - **Structural indexing**: SIMD compares and table lookups classify each 64-byte block into bitmasks: delimiter, quote, newline and CR, escape, comment prefix, whitespace. Quoted regions are masked out with a prefix XOR over the quote mask (carry-less multiply on x86-64 and arm64). RFC 4180 doubled quotes toggle the mask twice, so they need no special case. For backslash-escaped dialects, quotes preceded by an odd-length run of backslashes are removed first, as simdjson does. Whitespace-run delimiters keep only the first byte of each run. The surviving bits become field-boundary indexes.
   - **Exact parallel chunking**: A first pass counts quote parity per byte range at memory bandwidth. A prefix XOR across ranges gives each range's starting quote state, so every range begins at its first unquoted newline and all cores parse it, including files whose quoted fields contain newlines. One case can't use parity: a comment prefix is set and comment lines contain quotes (the sniffer detects this). Those files parse speculatively instead: each range assumes it starts outside quotes, the assumption is checked against the previous range's end state, and a range that guessed wrong is reparsed.
   - **Field conversion**: Only the columns the spec keeps are converted; the index skips the rest. Integers take a SWAR fast path (8 digits per step), and floats use the Eisel–Lemire algorithm directly on byte slices. UTF-8 is validated with SIMD in the same pass rather than in a separate one.
   - **Decompression**: A gzip stream is decompressed by one thread feeding the parsers. Multi-member (BGZF) gzip and multi-frame zstd decompress in parallel.
   - **Tail padding**: SIMD kernels read whole blocks. The last partial block of a memory-mapped file is copied into a padded buffer rather than read past the end of the mapping, the same approach as simdjson's padded memory map.
2. **ID resolution**:
   - Dense-integer fast path (§1.2): none needed.
   - Otherwise, distinct logical IDs are collected with a hash table while it fits within the budget. Beyond that, IDs are hash-partitioned to spill files and each partition is deduplicated separately. The persisted `physical_of` table and `logical_of` column are written, and edge endpoints are then rewritten to physical IDs in a streaming pass.
   - With `reorder` set, the permutation is computed from degrees counted during parsing (or a BFS over a first CSR pass) and applied in the same rewrite.
3. **Bucketed CSR build**: Edges, as (source, target, edge ID) records, are radix-partitioned by source ID range into bucket files written sequentially; each bucket's size is chosen to fit within the budget. Each bucket is then loaded, sorted by (source, target), encoded, and appended to the partition files in order. The `in` partition repeats this keyed by target. Undirected types emit both orientations into one `both` build. Degrees counted during parsing size the `offsets` array up front.
4. **Columns**: Imported property and feature columns are written as Arrow IPC. Edge columns are written in edge-ID order, which for imported edges is `out` order (§1.1). Attached files are registered with their fingerprints.
5. **Catalog and statistics** are written from counters gathered in the passes above.
6. **Commit**: The ingest spec is added to the new generation's `specs/` (§1.0), the new generation's checksums go into a new `MANIFEST`, and the manifest is switched atomically. Bulk ingest doesn't go through the WAL.

Progress (bytes, rows, phase) is reported to the Python, CLI, and web surfaces, and ingest can be cancelled; a cancelled or crashed ingest leaves the previous generation untouched.

**Append ingest (0.1)**: Ingesting more files into an existing bundle is a generation write (§1.0). New nodes extend the ID space as new ranges, and their logical IDs extend the ID index. New relationship types get new partitions. For an existing type, the new edges get a new edge-ID range at the end of the space (§1.1). They are bucketed and sorted as above and merged with the type's existing partition in one sequential pass, which from then on stores explicit edge IDs. Only the touched types are rewritten, and existing edge IDs and edge columns stay valid. After 1.0, small additions can go through the transactional write path instead (§5).

### 2.6 Errors and Rejects

- Every parse error carries file, line, column, the offending text, and the expected type.
- `on_error: fail` (default) stops at the first error. `on_error: skip` writes each bad row to `<rejects_directory>/<input name>.csv` with the columns `file`, `line`, `column`, `reason`, and `text`, and the ingest report gives the totals. The default directory is `rejects/gen-N/` in the bundle, outside every generation (§1.0), or inside a temporary database, deleted with it.
- The ingest report also lists inferred types, created implicit nodes, deduplicated edges, self-loops, reciprocity, and elapsed time per phase.

### 2.7 Attach vs. Import

| Input | Default | Why |
| :--- | :--- | :--- |
| Text (delimited, JSON Lines) | `import` | Text has no random access or statistics; re-parsing on every query would be slow |
| Parquet | `attach` | Pushdown scans are fast; nothing is copied |
| Arrow IPC / Feather, `.npy`, stored `.npz` members | `attach` | Zero-copy mmap with O(1) random access |
| In-memory frames | `import` when persisted; referenced in place for temporary databases | Their memory belongs to the Python process |
| Compressed `.npz` members | `import` | Deflate streams have no random access |
| Remote URLs (any container) | `import` | Remote data can't be memory-mapped, and repeated remote reads are slow and may be billed. `LOAD FROM` can still scan remote Parquet with pushdown without importing (§2.8) |
| Kùzu export | Per data file (CSV imported, Parquet attached) | Same rules as the containers above |

Topology and the ID index are always built in the bundle, so even with every property attached, ingest makes one pass over the edge data. "Zero-copy" refers to property data, not to topology.

### 2.8 Querying Files Without a Bundle

DuckDB lets users query a file with no setup step. HopGraph offers the same at two levels:

- **A graph from files in one call**: `hopgraph edges.csv` (CLI), `hopgraph ui edges.csv`, and `hopgraph.read_graph("edges.csv", directed=False)` sniff the inputs and ingest them into a temporary database (in `temp_directory`, deleted on close). When every sniffed guess is confident, there is no review step. Otherwise the call fails with the override that resolves the ambiguity (§2.3). `db.save("graph.hop")` turns a temporary database into a bundle by moving its generation, without re-ingesting.
- **Rows from files, in Cypher**: `LOAD FROM '<path or URL>' [WITH (options)] AS row` scans any supported container as rows without building a graph. It uses the same readers, sniffer, and projection/predicate/`LIMIT` pushdown. It previews files, feeds `UNWIND`/`MERGE`, and joins file rows to graph nodes through the ID index:

```cypher
LOAD FROM 'labels.csv' AS row
MATCH (p:Paper {id: row.paper_id})
RETURN row.label, avg(p.year)
```

- **Python frames**: `LOAD FROM $frame` takes a Polars, pandas, or Arrow object as a parameter. An unbound name (`LOAD FROM df`) resolves to a frame of that name in the caller's scope, as DuckDB's replacement scans do.

---

## 3. The Query Engine: Vectorized Push-Based

Standard graph databases use pull-based iterators: find one neighbor, then find its neighbor. HopGraph uses a push-based vectorized engine, as DuckDB does for SQL, with a cost-based, morsel-driven Brain.

### 3.1 The Logical Planner

For `MATCH (a)-[:FOLLOWS]->(b) WHERE b.age > 30`:

1. **Parsing and binding**: A hand-written recursive-descent parser, with precedence climbing for expressions and a context-sensitive lexer ([decision 0002](decisions/0002-cypher-parser.md)), turns text into an AST, and names (labels, relationship types, property keys) are bound against the catalog (§1.5). Unknown names produce errors that suggest the nearest known name. A reviewed query corpus, the openCypher TCK's parse cases, and fuzzing (no panics; print and re-parse gives the same tree) stand in for a generator's ambiguity check.
2. **Rule-based rewrites**, always beneficial:
   - **Predicate pushdown**: `age > 30` moves as close to the scan as possible, including into Parquet row-group scans.
   - **Relationship-type pushdown**: Pattern types select partitions.
   - **Constant folding**.
3. **Expand-into detection**: When both `a` and `b` are already bound, Expand becomes a "check edge" operation: a binary search of `a`'s neighbor list, over the block headers when the partition is compressed (§1.1).

**Language surface (0.1)**:

- **Clauses**: `MATCH`, `OPTIONAL MATCH`, `WHERE`, `WITH`, `RETURN`, `ORDER BY`, `SKIP`, `LIMIT`, `UNWIND`, `UNION` / `UNION ALL`, `CALL` (procedures), `LOAD FROM` (§2.8), `COPY (<query>) TO '<path>'` and `COPY <label | type> TO '<path>'` (CSV, Parquet, JSON Lines), `EXPLAIN`, and `PROFILE`. Write clauses arrive in 1.0 (§3.6).
- **Patterns**: Directed and undirected (§3.5), variable-length (§3.4), multiple labels, relationship-type alternation, and shortest paths through `shortestPath()` / `allShortestPaths()` as well as Kùzu's `*SHORTEST` / `*ALL SHORTEST` forms.
- **Expressions**: `CASE`, `EXISTS { … }` subqueries, list comprehensions, quantifiers (`any`, `all`, `none`, `single`), and parameters.
- **Function library**: Math, string, list, temporal (time-zone aware), type conversion, and aggregates (`count`, `sum`, `avg`, `min`, `max`, `collect`, `stdev`, `percentileCont`, `percentileDisc`).
- **Kùzu dialect**: Kùzu forms that are cheap to accept are accepted, so migrated queries (§2.2) mostly run unchanged.
- **Procedures**: `db.schema.*`; `hopgraph.algo.*` and `hopgraph.algo.beta.*` (§4.1); `hopgraph.graph.*` (§4.4); `hopgraph.generate.*` (§4.7); `hopgraph.sniff(paths)` and `hopgraph.ingest(spec)`, which drive the same ingest spec as Python and the CLI (§2); `hopgraph.set` / `hopgraph.reset` / `hopgraph.settings` (§6.5); and `hopgraph.install` / `hopgraph.load` / `hopgraph.extensions` after 1.0 (§6.6). Extension procedures are named `<extension>.<name>` (§6.6).

### 3.2 The Physical Optimizer

A cost-based optimizer (CBO) works from the catalog statistics (§1.5):

- **Cardinality**: Node counts per label; edge counts per relationship type.
- **Histograms and sketches**: Value distributions and distinct counts per column.
- **Degree statistics**: Average degree and skew per relationship type and direction.
- **Access paths**: The ID index, secondary indexes (1.0), virtual-column kinds (O(1) mmap vs. Parquet page decode), and vector indexes (post-1.0).

**Entry-point selection and join reordering**: The order of hops dominates a graph query's cost. HopGraph estimates the cardinality of every possible starting point (label scan, ID lookup, index lookup, or pushed-down file scan) and starts from the smallest, so the fewest morsels flow through the pipeline. Late property fetches from Parquet virtual columns are priced at page-decode cost, so plans that fetch those properties after a large expansion are penalized.

**Physical operators**

| Operator | Role |
| :--- | :--- |
| `Scan` | Label bitset, all nodes, or attached-file scan with projection/predicate/`LIMIT` pushdown |
| `IdLookup` | Logical-ID lookup through the ID index |
| `IndexLookup` | Secondary-index equality lookup (1.0) |
| `Filter` | SIMD predicate evaluation producing selection vectors |
| `Expand` | One hop over typed CSR partitions |
| `ExpandInto` | Edge existence check between bound nodes |
| `VarLengthExpand` | Zero-allocation BFS for `*min..max` patterns (§3.4) |
| `Project` | Late property fetch by physical ID |
| `Aggregate`, `Sort`, `TopK` | Hash aggregation and sorting, spillable under `memory_limit` |
| `Unwind` | Expands a list into rows |
| `Create` / `Merge` / `Set` / `Delete` | Write operators (1.0, §3.6) |
| `Limit` | Early termination, pushed down when there is no ordering |
| `ProcedureCall` | Algorithms, schema, and ingest procedures |
| `OptionalExpand` | Left-outer expand for `OPTIONAL MATCH` |
| `Intersect` | Multiway sorted-list intersection for cyclic patterns (§3.7) |
| `ShortestPath` | Bidirectional BFS (unweighted) or Dijkstra (weighted) between bound endpoints |
| `SemiJoin` | `EXISTS { … }` subqueries and pattern predicates |
| `Union` | `UNION` / `UNION ALL` |
| `Flatten` | Expands factorized groups into flat rows where an operator requires them (§3.7) |
| `LoadFrom` | Row scan of a file, URL, or frame (§2.8) |
| `CopyTo` | Streams a result to CSV, Parquet, or JSON Lines |

### 3.3 Morsel-Driven Execution

The design is inspired by the HyPer and DuckDB morsel papers.

**A. The morsel**: a batch of up to 2,048 physical IDs or about 65,000 neighbor entries, whichever is reached first; kernels whose cost per entry varies (triangle count) add a cost estimate to the weight. Work is split into many morsels instead of one thread per query ([decision 0003](decisions/0003-morsel-scheduler.md)).

- **One pool with priorities**: Queries, algorithms, and ingest share one pool of `threads` workers. Each job has per-worker deques; at every morsel boundary a worker takes the highest-priority job with work, so a short query keeps its idle latency while PageRank runs.
- **Degree-aware splitting as work is taken**: A taken task is halved by weight until it fits the budget, splitting a supernode's neighbor list into ranges. It happens lazily in the scheduler, not in each kernel, so no serial pass precedes the first morsel.
- **Work stealing**: Idle workers steal tasks from busy workers' deques.

**B. Push-based vectorization**:

1. `Scan` (or `IdLookup`, or `IndexLookup`) pushes a morsel of IDs to `Filter`.
2. `Filter` applies SIMD masks and pushes survivors to `Expand`.
3. `Expand` finds all neighbors in the requested partitions and appends them as a new factorized group (§3.7), then pushes the batch to the next stage.
4. `Project` fetches properties only for rows that reach the end.

**C. Vectorized kernels**: Hot paths (text structural indexing, neighbor decode, filter, projection, label intersection) are pre-compiled SIMD kernels. The CPU is probed once per process; each session's plans then use the session's `simd_tier`, at or below the detected tier, chosen at plan time. The pipeline is type-specialized at plan time, so there is no runtime dispatch per row. As in simdjson, every kernel has a portable fallback. The tier in use (e.g. AVX-512, AVX2, NEON, fallback) is the `simd_tier` setting (§6.5), and CI forces each lower tier so every kernel is tested on every runner.

**D. Cancellation and progress**: Every pipeline checks a cancellation flag between morsels and reports progress, so Ctrl-C in the REPL, a Jupyter interrupt, or the UI's stop button ends a query promptly.

**E. JIT compilation (post-1.0)**: For complex queries, HopGraph may generate machine code (LLVM or Cranelift) that fuses operators into one loop. It is adopted only if the benchmark harness shows a gain over the pre-compiled kernels.

### 3.4 Variable-Length Paths

Recursive traversals (`*0..`, `*1..k`, reachability, cycle checks) follow two rules: **traverse structure first, fetch properties last**, and **always filter by relationship type**.

- **Structure first**: `VarLengthExpand` runs entirely on CSR partitions; properties are fetched only for rows that survive to `Project`.
- **Zero-allocation BFS**: The frontier and next frontier are reusable morsel buffers over dense physical IDs. A visited bitset prevents revisits, and parent arrays (physical ID + edge ID) replace per-step path vectors. Nothing is allocated or cloned per hop.
- **Direction-optimizing BFS**: When the frontier is a large fraction of the graph, BFS switches from top-down (push) to bottom-up (pull over `in`/`both`), which cuts the edges examined on low-diameter social graphs.
- **Semantics**: Patterns that need only endpoints (reachability, `*0..` closure, cycle checks) use visited-set BFS. Patterns that bind the path variable enumerate trails (no repeated relationship), bounded by the maximum hop count, and materialize paths only for emitted rows.
- **Targets**: In PLAN.md (k-hop latency).

### 3.5 Undirected Pattern Semantics

- `(a)-[:T]-(b)` on an undirected type returns each edge once per binding orientation, as in Cypher on directed data.
- `(a)-[:T]->(b)` on an undirected type matches either orientation, and the planner emits a notice. This keeps queries written for directed data working.
- On a directed type, `-[:T]-` reads `out` ∪ `in`.

### 3.6 Write Semantics (1.0)

Pipelines that re-ingest facts need idempotent writes, and analysts need small targeted edits. Bulk results already persist through generation writes from 0.1 (§1.0); this section adds transactional writes.

- **`CREATE`**: Strict. It fails on a duplicate logical ID, a uniqueness violation, or an edge whose endpoints aren't visible. All checks run before the WAL append, so a failed statement leaves no log record.
- **`MERGE`**: Idempotent upsert that matches the whole pattern and creates it if absent, with `ON CREATE SET` / `ON MATCH SET`. With a uniqueness constraint the match is an `IndexLookup`. The single writer (§5) makes concurrent `MERGE` races impossible.
- **`UNWIND`**: Expands a list, typically a `$batch` parameter, into rows processed as morsels.
- **`SET` / `DELETE` / `DETACH DELETE`**: Property updates go to the Delta Tier (§1.4G); deletions set tombstones (§5.3).

```cypher
UNWIND $facts AS f
MERGE (s:Entity {uri: f.subject})
MERGE (o:Entity {uri: f.object})
MERGE (s)-[r:RELATED {predicate: f.predicate}]->(o)
  ON CREATE SET r.confidence = f.confidence
  ON MATCH  SET r.confidence = max(r.confidence, f.confidence)
```

### 3.7 Factorized Results and Multiway Joins

Flat row-at-a-time results blow up on graphs. A 2-hop pattern from a node of degree $10^4$ whose neighbors also have degree $10^4$ produces $10^8$ rows, most of them repeating the same prefix. Factorization and worst-case optimal joins are Kùzu's main execution advantages, and HopGraph adopts both.

**Factorized batches** ([decision 0004](decisions/0004-factorized-representation.md)). An intermediate batch is a tree of vector groups instead of a flat table. `Expand` appends a child group that holds each parent row's neighbors as a run instead of repeating the parent's columns per neighbor. A run is **implicit**, a borrowed slice of a CSR list (often the decoded block itself), or **explicit**, a selection left by a filter. Rules R1–R7 of the M0-37 spike (spikes/factorized/README.md) say what each operator does on a group tree.

- Filters, projections, and aggregates that touch one group run on it directly.
- `count(*)`, `sum`, and other decomposable aggregates multiply and sum over groups without enumerating rows; a 2-hop count is a sum of degrees.
- `Flatten` expands groups only where an operator needs flat rows (`ORDER BY` across groups, output), and a `LIMIT` above it stops flattening early. Results leave the engine as flat Arrow.

**Multiway intersection (worst-case optimal join).** Planned as `Expand` + `ExpandInto`, cyclic patterns (triangles, 4-cycles, cliques) materialize every open wedge first. Instead, the CBO chooses `Intersect` when a pattern variable is constrained by two or more already-bound variables. `Intersect` intersects their sorted neighbor lists (§1.1) with a SIMD block-wise merge, galloping when sizes are skewed, and binds only the common neighbors. Every neighbor list is already stored sorted, so this needs no extra index.

**Brain specs**

| Feature | Design Detail |
| :--- | :--- |
| Parallelism | Work-stealing morsel scheduler with degree-aware splitting |
| Deduplication | Dense bitsets for visited nodes; Roaring for sparse sets |
| Intermediate data | Factorized vector groups, flattened to Arrow RecordBatches at output; buffers reused across morsels |
| Memory | Aggregations, sorts, and joins spill under `memory_limit` |
| Plan caching | Query ASTs are hashed; repeated queries reuse the cached physical plan |

---

## 4. Graph Analytics: In-Engine Algorithms

The Graph Data Science loop (*Project → Load → Execute → Store*) normally copies the graph into a separate in-memory projection, as Neo4j GDS does. HopGraph runs algorithms in the engine on the stored CSR partitions, label bitsets, and tombstones of a snapshot. Projections are views (§4.4), not copies.

Two references set the bar: **Neo4j GDS** for breadth and workflow (projections, execution modes, memory estimation, ML-oriented algorithms), and **NetworKit** and the **GAP Benchmark Suite** (GAPBS) for raw shared-memory speed. HopGraph has to come close to the latter on graphs that fit in RAM, and keep running where they can't.

### 4.1 Algorithm Catalog

Algorithms are published in two tiers: **stable** (`hopgraph.algo.*`; names, parameters, and result semantics fixed from 1.0) and **beta** (`hopgraph.algo.beta.*`; may change).

| Category | Algorithms (implementation) | Milestone |
| :--- | :--- | :--- |
| Statistics | Degree distribution, reciprocity, density, component size distribution, average clustering coefficient (exact or sampled), degree assortativity, diameter (exact via iFUB where feasible, otherwise bounds), effective diameter (HyperANF), modularity and conductance of a given partition | 0.1 |
| Traversal & paths | BFS / k-hop (direction-optimizing), DFS, single-source shortest paths (unweighted BFS; Dijkstra; parallel delta-stepping; Bellman-Ford for negative weights), A*, Yen's k shortest paths, all-pairs on small subgraphs, topological sort, longest path in a DAG, minimum spanning forest (parallel Borůvka) | 0.1 |
| Centrality | Degree; PageRank, personalized PageRank, ArticleRank; eigenvector; Katz; HITS; betweenness (exact Brandes on small graphs; sampled with (ε, δ) guarantees, e.g. Riondato–Kornaropoulos or KADABRA, on large ones); closeness and harmonic (exact on small graphs; top-k and sampled estimates on large ones); bridges and articulation points | 0.1 |
| Community | WCC (Afforest-style union-find), SCC (parallel), label propagation, Louvain (parallel local moving), Leiden (with refinement); all seedable from a previous result | 0.1 |
| Structure | Triangle count and listing (degree-ordered orientation with sorted-list intersection), local clustering coefficient, k-core decomposition (parallel bucketing), k-clique counting for small k (via `Intersect`, §3.7), cycle detection | 0.1 |
| Similarity | Jaccard and Overlap on neighborhoods (top-k per node); cosine, Pearson, and Euclidean on feature columns; approximate k-nearest-neighbor graph on feature columns (NN-descent) | 0.1 |
| Link prediction | Common neighbors, Adamic–Adar, resource allocation, preferential attachment, total neighbors, same community, as Cypher functions and as batch procedures over candidate pairs; leakage-safe edge splits with negative sampling (§4.4) | 0.1 |
| Embeddings | FastRP, written as a feature column and streamed to disk when larger than RAM | 0.1 |
| ML support | Uniform node/edge sampling, neighborhood sampling (fan-out per hop), random-walk-with-restart subgraph sampling, induced and k-hop ego subgraphs, random walks (uniform and node2vec-biased) | 0.1 |
| Graph ML track | Node2Vec and HashGNN embeddings, influence maximization (CELF), max flow and min-cost flow, Steiner trees, overlapping communities (speaker-listener LPA), graph coloring, incremental algorithm updates after writes | Post-1.0 (PLAN T8) |

- **Weights** come from edge property columns (invariant 3), never from the topology.
- **Direction**: §2.4 by default, overridable per call with `orientation` (§4.2).
- **Memory**: Working arrays are O(V) per algorithm (e.g. two float arrays for PageRank) and are charged to `memory_limit`. Edges are streamed from the stored CSR or the decoded cache (§4.5), so the edge count does not drive RSS. Outputs larger than RAM (e.g. FastRP on ogbn-papers100M) are written to disk column by column.
- **Parallelism**: Algorithms use the morsel scheduler with degree-aware splitting (§3.3).
- **Determinism**: Randomized algorithms (sampling, Louvain/Leiden, random walks, sampled centralities, FastRP, NN-descent, edge splits) take a `random_seed` and are reproducible for a given seed and thread count.
- **Approximation contracts**: Sampled algorithms take their error target (`epsilon`, `delta`, or a sample count) explicitly, and the `stats` mode reports what was achieved.
- **Out of scope**: Clustering on feature vectors (K-means, HDBSCAN), feature scaling, and ML training pipelines with a model catalog stay in scikit-learn, Polars, and PyG. HopGraph supplies the graph-side inputs: features, embeddings, splits, and samples.

### 4.2 Modes and Configuration

Every algorithm runs in one of five modes, as in Neo4j GDS:

- **`stream`**: Returns results as Arrow (Polars/pandas in Python, a table in the CLI, a result set in the web explorer).
- **`stats`**: Returns only a summary, without per-node output: for example component count and size percentiles, modularity, the PageRank distribution, iterations to convergence, or the achieved error of a sampled algorithm.
- **`mutate`**: Attaches results as an in-memory session column (`InMem`, §1.7D) that later queries, projections, and the web explorer can use.
- **`write`**: Persists results into the Property Store. In 0.1 it is a generation write (§1.0): one call adds or replaces a native column, or for similarity, KNN, and link prediction adds a new relationship type with a typed `score` edge property, and it requires the read-write lock. From 1.0 it can also run inside a write transaction, so it combines with other writes.
- **`estimate`**: Predicts working memory, decoded-cache use, and output size from catalog statistics without running. It reports whether the run fits `memory_limit`, and if not, which change would make it fit (sampling, a smaller projection, a larger limit). Every other mode performs the same check first and fails before starting, never midway.

**Common configuration**

| Key | Meaning |
| :--- | :--- |
| `labels`, `rel_types` | Partition selection (§4.4) |
| `node_filter`, `edge_filter` | Predicate masks (§4.4) |
| `orientation` | `natural` (default), `reverse`, or `undirected`; overrides the per-type rules of §2.4 |
| `weight` | Edge property column for weighted variants |
| `aggregation` | How parallel edges combine: `none` (multigraph, default), `count`, `sum`, `min`, `max`, or `single` |
| `seed_property` | Initial values (e.g. previous communities or ranks) for incremental reruns after an append ingest |
| `random_seed` | Determinism (§4.1) |
| `max_iterations`, `tolerance` | Iterative algorithms |
| `threads` | Per-call override of the `threads` setting |

### 4.3 GNN Training at Scale

`to_pyg()` hands over whole tensors, which only works when the graph fits in RAM. For larger graphs, HopGraph implements PyTorch Geometric's remote-backend interfaces:

- **`FeatureStore`**: Serves feature rows by node (or edge) ID from feature columns, including FastRP output: zero-copy slices of memory-mapped native, `.npy`, or stored `.npz` columns, and page-cache reads for Parquet.
- **`GraphStore` and sampler**: Serves per-type adjacency and runs neighborhood sampling (fan-out per hop, §4.1) in the engine, multi-threaded and seeded. Sampled subgraphs go to PyG's `NeighborLoader` and `LinkNeighborLoader`; link-prediction training uses the edge splits of §4.4.
- **Memory**: Each mini-batch costs only its sampled subgraph and feature rows, so ogbn-papers100M (111M nodes, 1.6B edges, 57 GB of features) trains on the 16 GB reference machine.

### 4.4 Projections

GDS copies the stored graph into an in-memory projection before every analysis, and the projection must fit in the JVM heap. HopGraph's projections are views over the stored CSR:

- **Partition selection**: Labels and relationship types choose partitions, at no cost.
- **Filters**: Node and edge predicates (any Cypher expression over properties, including `mutate` columns) are evaluated once into bitset masks, and algorithms skip masked nodes and edges. The cost is one column scan and at most $V/8 + E/8$ bytes.
- **Orientation and aggregation**: Applied while reading neighbor lists. Aggregating parallel edges needs no extra pass, because sorted neighbor lists keep parallel edges adjacent.
- **Derived relationship types**: A Cypher pattern that returns `(source, target[, weight])` rows becomes a relationship type, e.g. a co-authorship graph from an author–paper graph. It is built by the bucketed CSR builder (§2.5), either session-scoped (partition files in `temp_directory`, freed on close) or persisted as a generation write.
- **Edge splits**: `split_edges(rel_type, test=0.1, val=0.1, negatives=1.0, random_seed=…)` creates derived `…_TRAIN`, `…_VAL`, and `…_TEST` types plus negative samples. Algorithms and samplers on the training projection never see held-out edges.
- **Named projections**: `CALL hopgraph.graph.create('name', {labels, rel_types, node_filter, edge_filter, orientation, aggregation})` registers a projection for the session so Cypher procedures can refer to it by name; Python's `db.graph(…)` returns the same object. A projection holds masks and derived partitions, never a copy of the stored graph.

### 4.5 Algorithm Performance

1. **Decode cost is budgeted.** Compressed neighbor lists (§1.1) save memory and bandwidth but cost decode time; block decoding is SIMD bit-unpacking plus a prefix sum. Ingest stores partitions fixed-width by default, because compression costs 1.3–3.9× on PageRank, BFS, and WCC in memory ([decision 0009](decisions/0009-topology-encoding.md)). For compressed partitions, iterative algorithms (PageRank, label propagation, Louvain, FastRP) decode a partition once into a fixed-width in-memory copy, the **decoded cache** (`decoded_cache = auto`), when it fits within `memory_limit`, and reuse it across iterations; otherwise every iteration streams the compressed form. Single traversals never decode a whole partition: on LiveJournal that costs four times a whole BFS.
2. **Vertex order is chosen at ingest.** Physical IDs are internal, so ingest can renumber nodes for cache locality (`reorder`, §1.2). The default is `none` ([decision 0010](decisions/0010-reorder.md)): degree order was slower almost everywhere, because it concentrates the hubs in the first morsels, and BFS order gained at most 18%.
3. **Push or pull, sparse or dense frontiers.** Frontier-based algorithms (BFS, SSSP, label propagation, k-core peeling) switch between sparse queues with push and dense bitmaps with pull according to frontier size, generalizing direction-optimizing BFS (§3.4).
4. **Synchronization-light kernels.** These include union-find WCC with sampling (Afforest), degree-ordered triangle counting, bucketed parallel k-core, Louvain with buffered moves, and per-thread accumulators merged at morsel boundaries. Atomics are used only where nothing cheaper works.
5. **Weights in traversal order.** A weighted algorithm reads the weight column by edge ID. For imported edges that is `out` order, so the reads are sequential. Edges from attached files have arbitrary edge IDs, so the decoded cache stores their weights alongside the neighbors.
6. **Measured against the best.** Every 0.1 algorithm has a NetworKit, GAPBS, igraph, or GDS reference in the benchmark harness, with per-algorithm targets in PLAN.md.

### 4.6 Custom Algorithms

GDS offers a Pregel API in Java. HopGraph exposes the operation most custom graph algorithms reduce to, **neighborhood aggregation**, directly to Python:

- `g.aggregate_neighbors(values, op="sum", direction="in", weight=None, frontier=None)` takes an array indexed by the projection's node order (`g.node_ids()` maps it to logical IDs). It returns, for each node, the `sum`, `min`, `max`, `mean`, `count`, `or`, `argmin`, or `argmax` of its neighbors' values, optionally weighted and restricted to a frontier mask. It is a sparse matrix–vector product over a semiring, run by the engine's parallel kernels on the stored CSR.
- A Python loop of these calls implements PageRank variants, label propagation, diffusion, and belief propagation at engine speed. Only O(V) arrays cross the boundary, without copies.
- Rust vertex programs (Pregel-style) through the extension ABI are post-1.0 (PLAN T7).

### 4.7 Graph Generators

`hopgraph.generate.<model>(…, random_seed=…)` and `hopgraph generate` build synthetic graphs straight into the CSR builder (§2.5), in a temporary database or a bundle. Models: Erdős–Rényi (G(n, p) and G(n, m)), Barabási–Albert, R-MAT / Kronecker (Graph500 parameters), stochastic block model, and LFR (planted communities for evaluating community detection). Generation is parallel and deterministic for a given seed and thread count, so tests and benchmarks can scale graphs without downloads.

---

## 5. Transactions: Single-Writer MVCC ("The Pulse")

HopGraph provides ACID guarantees without a lock manager: one writer at a time, any number of readers, each reader on a stable snapshot.

### 5.1 Snapshot Isolation

- **One writer**: Within a process, write transactions are serialized by a writer lock. Across processes, the bundle `LOCK` allows one read-write process plus any number of read-only processes at the same time; each reader pins the generation it opened (§1.0).
- **CSN**: A commit sequence number is assigned at commit, in commit order.
- **Versions**: Every Delta-Tier version (node, edge, property value) carries `created_csn` and, once ended, `ended_csn`. Uncommitted versions carry the writer's private marker and are invisible to everyone else.
- **Snapshot**: A reader takes the watermark $S$ (latest durable CSN) at start:

$$visible(v) \iff v.created\_csn \le S \;\land\; \lnot\big(v.ended\_csn \ne \text{NULL} \land v.ended\_csn \le S\big)$$

- **No write-write conflicts**: With one writer there are none to detect. Uniqueness constraints are checked by the writer against its own view before the WAL append.

### 5.2 The WAL

- **Sequential append**: Records are appended to pre-allocated log segments in `wal/`.
- **Durability modes**: `full` (default) calls `fsync` at each commit; `relaxed` calls `fsync` at most every N milliseconds, for pipelines that can replay their input.
- **Pre-commit validation**: Constraint, duplicate-ID, and endpoint checks run before any record is appended.
- **Bulk paths bypass the WAL**: Generation writes (§1.0) commit by the atomic manifest switch. These are ingest, append ingest, `materialize`, `refresh`, `write`-mode results, persisted derived relationship types, and generator output. They exist from 0.1, before the WAL (1.0).
- **Recovery**: On open, the WAL is replayed from the current generation's checkpoint into the Delta Tier.

### 5.3 Tombstone Bitsets (Deletions)

- **Mechanism**: A deleted node or edge stays in the Static Tier's arrays; its bit is set in a Roaring tombstone bitset (with the deleting CSN, for snapshot visibility).
- **Query-time filtering**: Scans intersect with the live set (node tombstones); expansion filters by edge tombstones.
- **Result**: Deletion is O(1): a bit flip plus a WAL record. Space is reclaimed by compaction.

### 5.4 Time Travel and Snapshot Diff (post-1.0)

Snapshots are cheap because versions carry CSNs. Querying an older state requires its data to still exist, so time travel is bounded by a **retention policy**: the last N generations, or generations younger than a duration, are kept on disk together with their WAL segments. Within that range a query can target any CSN, and a snapshot diff reports added, removed, and modified nodes and edges with prior and new property values. Storage overhead is proportional to the data changed during the retention window, not zero.

### 5.5 Checkpoint and Compaction

- **Checkpoint**: Folds the Delta Tier into a new generation: new Static partitions for the touched relationship types, new or patched property columns, and persisted indexes. It runs in the background when the Delta Tier exceeds a size threshold, on explicit `CHECKPOINT`, and on clean close.
- **Atomic switch**: New files are written and `fsync`ed, then `MANIFEST` is switched. A crash mid-checkpoint leaves the old generation and the WAL, from which the next open recovers.
- **Compaction**: Removes tombstoned entries, renumbers native nodes and edges densely, and rewrites the ID index (§1.2). It respects the retention policy and runs only when tombstones exceed a threshold or on request.

### 5.6 ACID Properties

| Property | Implementation |
| :--- | :--- |
| Atomicity | A commit record seals each transaction in the WAL; bulk operations commit by manifest switch |
| Consistency | Constraints and endpoint checks run before the WAL append |
| Isolation | Snapshot isolation; a single writer rules out write-write anomalies |
| Durability | `fsync` of WAL (mode `full`) or of the new generation's files before success is returned |

---

## 6. Interfaces

### 6.1 The Core C ABI

The Rust core is exposed through a stable C ABI (`libhopgraph_c`, or `hopgraph_c.dll` on Windows; the `hopgraph` name belongs to the CLI binary): open/close, settings, ingest, query, result streaming via the Arrow C Data and C Stream Interfaces, registration of caller-owned Arrow streams (for frame ingest and `LOAD FROM $frame`), procedures, progress callbacks, cancellation, and the UI server. Every surface below uses it, so there is exactly one engine.

### 6.2 CLI: `hopgraph`

**Invocation**

| Form | Behavior |
| :--- | :--- |
| `hopgraph` | REPL on a temporary database |
| `hopgraph graph.hop` | REPL on a bundle |
| `hopgraph edges.csv [files…]` | Sniff and ingest into a temporary database (§2.8), then open the REPL |
| `hopgraph <bundle | files> -c "<cypher>"` | Run one statement and exit; `-csv`, `-json`, `-markdown` select the output format |
| `hopgraph <bundle> < script.cypher` | Run statements from stdin; the exit code is non-zero on the first error |

**Commands**

| Command | Purpose |
| :--- | :--- |
| `hopgraph sniff <files…>` | Show the proposed ingest spec |
| `hopgraph ingest <bundle> --edges … --nodes … [--undirected] [--spec file]` | Ingest files or URLs; into an existing bundle, an append ingest (§2.5) |
| `hopgraph stats <bundle>` | Summary statistics |
| `hopgraph ui <bundle | files> [--allow-writes]` | Start the web explorer and open the browser; `--allow-writes` enables bundle-changing actions (§7.1) |
| `hopgraph export <bundle> …` | Write CSV / Parquet / GEXF / GraphML |
| `hopgraph dump` / `restore` / `rebuild` | Carry data across format versions (§6.7) |
| `hopgraph refresh <bundle>` | Re-validate changed attached files and rebuild what depends on them (§1.0) |
| `hopgraph materialize <bundle> <column>` | Import a virtual column into a native one (§1.4C) |
| `hopgraph datasets [list | get <name>]` | Demo and benchmark datasets (§6.8) |
| `hopgraph generate <model> <bundle> …` | Build a synthetic graph (§4.7) |
| `hopgraph verify <bundle>` | Full checksum verification |
| `hopgraph migrate <bundle>` (1.0) | Upgrade an older-format bundle |

**REPL**: Autocompletion of keywords, labels, relationship types, property keys, procedures, and settings from the catalog; syntax highlighting; multi-line statements; persistent history. Results are truncated to the terminal (`.maxrows`, `.maxwidth`) with row counts, and long statements show a progress bar. Ctrl-C cancels the running statement, not the session. Dot-commands: `.schema`, `.mode table|csv|json|markdown|line`, `.timer`, `.read <file>`, `.output <file>`, `.set <setting> <value>`, `.settings`, `.ingest`, `.ui`, `.help`.

### 6.3 Python: `hopgraph`

The Python package is a thin wrapper over the C ABI loaded with `ctypes`. The shared library does not link `libpython`, so one build serves every Python version, including free-threaded builds (3.14t and newer), which are tested with the GIL disabled; the package is thread-safe without the GIL. The native library loads on first use, thread-safely, and `import hopgraph` imports no optional dependency (Polars, pandas, PyArrow, NumPy, PyTorch). The wheel bundles the shared library, the CLI binary, and the web assets. The rules are in [specs/python-runtime.md](specs/python-runtime.md).

| API | Purpose |
| :--- | :--- |
| `hopgraph.connect(path=None, read_only=False, **settings)` | Open or create a bundle; no path means a temporary database deleted on close |
| `hopgraph.query(cypher, params)` | Query a module-level default temporary database, as `duckdb.sql()` does |
| `hopgraph.read_graph(files…, settings={…}, **spec)` | Sniff and ingest into a temporary database in one call (§2.8) |
| `db.sniff(files…)` | A `SniffResult`: `.spec`, an editable `IngestSpec` with JSON and file I/O, and `.findings`, the sniffer's evidence and warnings |
| `db.ingest(spec | nodes=…, edges=…, node_features=…, edge_features=…, adjacency=…, directed=…)` | Ingest files, URLs, or in-memory frames; into a non-empty bundle, an append ingest |
| `db.query(cypher, params)` | Result with `.show()`, `.pl()`, `.df()`, `.arrow()`, `.numpy()`; rich display in Jupyter |
| `db.schema` | Labels, relationship types, properties, statistics |
| `db.graph(labels=…, rel_types=…, node_filter=…, edge_filter=…, orientation=…, aggregation=…)` | Projection: a view with masks and no copy (§4.4) |
| `g.derive(name, cypher)`, `g.split_edges(…)` | Derived relationship types and leakage-safe splits (§4.4) |
| `g.algo.<name>(…)` | Algorithms with `.stream()`, `.stats()`, `.mutate(name)`, `.write(name)`, `.estimate()` (§4.2) |
| `g.aggregate_neighbors(…)`, `g.node_ids()` | Custom algorithms from Python (§4.6) |
| `hopgraph.generate.<model>(…)` | Synthetic graphs (§4.7) |
| `g.traverse(…)` | Fluent traversal API |
| `g.to_scipy()`, `g.to_pyg()`, `g.to_dgl()`, `g.to_networkx(max_edges=…)` | Exports to the ML/graph ecosystem |
| `g.pyg_backend()` | PyG `(FeatureStore, GraphStore)` pair for out-of-core training (§4.3) |
| `db.save(path)` | Persist a temporary database as a bundle |
| `db.set(name, value)`, `db.reset(name)`, `db.settings()` | Settings (§6.5); `hopgraph.set`, `hopgraph.reset`, and `hopgraph.settings` act on the module-level default connection |
| `db.refresh()`, `db.materialize(column)` | Attached-file maintenance (§1.0, §1.4C) |
| `db.dump(dir)`, `hopgraph.restore(dir, path)` | Carry data across format versions (§6.7) |
| `hopgraph.datasets.load(name)` | Demo and benchmark datasets (§6.8) |
| `db.ui(allow_writes=False)` | Start the web explorer; inline in Jupyter |
| `db.ui_selection()` | The nodes and edges currently selected in the explorer, as DataFrames |

**Zero-copy handoff**: Results implement the Arrow PyCapsule interface (`__arrow_c_stream__`), so Polars, pandas, and PyArrow wrap the engine's buffers without a copy. `.numpy()` and `to_pyg()` share fixed-width and feature-column buffers through the buffer protocol or DLPack. `to_scipy()` copies only when decoding compressed partitions.

**Fluent API**: Each method maps to a logical-plan operator: `traverse(label)` → `Scan`, `.filter(expr)` → `Filter`, `.out(type)` / `.in_(type)` / `.both(type)` → `Expand`, `.hop(k)` → `VarLengthExpand`, and `.collect()` runs the plan. `.filter()` accepts a defined subset of Polars expressions (column references, literals, comparisons, boolean logic, `is_in`, `is_null`, arithmetic). Anything outside that subset raises an error that names the unsupported expression instead of silently pulling data into Python.

**Ingest from frames**: Polars, pandas, and Arrow data is read through the Arrow C Data Interface without copying while the session runs, and copied into native columns only when persisted.

**DuckDB interop**: HopGraph results are Arrow streams, so DuckDB queries them directly (`result.arrow()`, or the result object itself wherever DuckDB accepts the Arrow PyCapsule interface). `db.ingest(edges=duckdb.sql("…").arrow())` builds a graph from any DuckDB query. Acceptance tests cover both directions (PLAN M4). A DuckDB extension that scans `.hop` bundles as node and edge tables is post-1.0 (PLAN T6).

### 6.4 Exports

| Target | Form |
| :--- | :--- |
| Files | CSV / Parquet edge and node tables; GEXF and GraphML for Gephi and Cytoscape |
| Cypher | `COPY (<query>) TO` and `COPY <label | type> TO` (§3.1) |
| SciPy | CSR matrix per relationship type (or union) |
| PyTorch Geometric / DGL | `edge_index` plus feature tensors from feature columns; out-of-core training through §4.3 |
| NetworkX | Bounded by `max_edges`; errors beyond it with a hint to sample or use a subgraph |
| DuckDB | Arrow (§6.3) |
| Whole database | `dump` (§6.7) |

### 6.5 Settings

| Setting | Default | Meaning |
| :--- | :--- | :--- |
| `memory_limit` | 75% of available memory | Cap on engine allocations (§1.3). Available memory is the smaller of physical RAM and the process's cgroup or job-object limit |
| `threads` | Available CPUs | Worker threads for queries, ingest, and algorithms. Available CPUs are the logical CPUs the process may use (affinity, cgroup quota, job object), performance and efficiency cores alike |
| `temp_directory` | Inside the bundle (`tmp/`) for read-write opens; OS temp dir for read-only opens and temporary databases | Spill files and temporary databases, in a per-session `hopgraph-<pid>-<random>/` subdirectory deleted on close; opening a directory also deletes subdirectories left by dead processes |
| `cache_directory` | The platform cache directory | Downloaded datasets (§6.8) |
| `io_mode` | `mmap` | `mmap`, the only mode in v0 (§1.3, [decision 0008](decisions/0008-io-mode.md)) |
| `decoded_cache` | `auto` | `auto` (decode compressed partitions for iterative algorithms when they fit in `memory_limit`) or `off` (§4.5) |
| `durability` (1.0) | `full` | WAL `fsync` policy (§5.2) |
| `ui_element_budget` | 50,000 | Maximum elements sent to the explorer (§7.2) |
| `progress` | `auto` | `auto` (on when the session is interactive: a terminal on stderr, or an IPython or Jupyter kernel), `on`, or `off` |
| `simd_tier` | Best tier the CPU supports | Kernel tier in use (§3.3C); can only be lowered, for testing and diagnosis |
| `sniff_strict` | `true` | Fail on low-confidence sniffer guesses instead of applying them (§2.3) |

Settings are set through `connect(**settings)` / `db.set()`, `CALL hopgraph.set('threads', 4)`, CLI flags (`--threads 4`) and `.set`, or `HOPGRAPH_<NAME>` environment variables, and some per call (`threads=` on an algorithm). The effective value comes from the highest-precedence source: per-call value, then session value (`set`), then open argument, then environment, then default. `db.reset(name)`, `CALL hopgraph.reset(name)`, and `.reset` drop the session value. `CALL hopgraph.settings()` lists current values and where each came from. Settings belong to the session; none are persisted in the bundle. Types, legal values, and errors are in [specs/settings.md](specs/settings.md).

### 6.6 Extensions

0.1 ships everything built in. Optional heavy features later move into loadable extensions so the core stays lean.

- **Form**: A dynamic library built against a versioned extension C ABI ([specs/extension-abi.md](specs/extension-abi.md)). It registers readers (containers, URL schemes), scalar and aggregate functions, procedures, and index types, and calls back into host services for errors, memory, temp files, cancellation, progress, settings, and queries. An extension loads at most once per process and is never unloaded.
- **Naming**: Built-in items are unprefixed and can't be shadowed. Everything an extension registers is named `<extension>.<name>` (`spatial.distance`, `CALL spatial.nearest(…)`), and `CALL hopgraph.extensions()` lists loaded and installed extensions with their items.
- **Install and load**: `CALL hopgraph.install('<name>')` downloads a signed build for the running version and platform from the official repository, and `CALL hopgraph.load('<name>')` loads it. A build is a `.hopext` file: the library followed by metadata and an Ed25519 signature that the host checks against its compiled-in keys. Unsigned builds load only with the `allow_unsigned_extensions` setting. Known extensions autoload on first use (e.g. an `s3://` URL). Offline install from a local file is supported.
- **Candidates**: Remote I/O (object_store with its TLS stack, [decision 0006](decisions/0006-remote-io-client.md): about 6.4 MB), vector search (§8.1), RDF import (§8.4), and additional formats (PLAN T1).
- **Timeline**: The ABI is designed in M0, and built-in features already register through it. Loading from disk ships post-1.0 (PLAN T7).

### 6.7 Dump, Restore, Rebuild

Before 1.0 the bundle format can change between releases (§1.0). Three commands carry data across versions:

- **`hopgraph dump <bundle> <dir>`**: Writes every label's nodes and every relationship type's edges as Parquet (logical IDs, namespaces, properties, feature columns), along with the catalog and an ingest spec that recreates the bundle. Attached columns are written out too, unless `--keep-attached` references the original files.
- **`hopgraph restore <dir> <bundle>`**: Ingests a dump with the current version.
- **`hopgraph rebuild <bundle> <new>`**: Re-runs the specs stored in the current generation's `specs/` against the original input files, verified by fingerprint. It is faster than dump and restore but drops `write`-mode results, materializations, and anything else ingest didn't produce, and it reports what it drops.

### 6.8 Datasets

`hopgraph.datasets.load(name)` and `hopgraph datasets get <name>` download, checksum, cache, and ingest well-known graphs with a prebuilt ingest spec. The catalog is drawn from the M0 dataset list (soc-LiveJournal1, com-Orkut, Twitter-2010, com-Friendster, ogbn-arxiv, ogbn-products, ogbn-papers100M), plus small teaching graphs (Zachary's karate club, Cora) that ship inside the wheel. `hopgraph.datasets.list()` shows names, sizes, and licenses. Downloads go to `cache_directory` (§6.5; environment variable `HOPGRAPH_CACHE_DIRECTORY`) and never happen implicitly.

---

## 7. The Web Explorer: "Live-View"

A native web interface ships in the same binary. The engine runs natively; the browser receives only what it displays.

### 7.1 Architecture

```mermaid
flowchart LR
  B[Browser app: TypeScript + WebGL] <-->|HTTP JSON + Arrow IPC streams| S[In-process server]
  S --> E[Same engine: plans, algorithms, catalog]
  P[Python / CLI session] --> E
```

- **In-process**: `hopgraph ui` and `db.ui()` start an HTTP server inside the process that already holds the database, so the explorer and a notebook share one engine, one snapshot model, and the session's `mutate` columns. `hopgraph ui edges.csv` opens a temporary database first (§2.8). Because the server runs in the holding process, the bundle lock (§1.0) never blocks it. The endpoints and stream schemas are in [specs/web-api.md](specs/web-api.md).
- **Embedded assets**: The compiled web app is embedded in the binary. It needs no network access or CDN and works offline.
- **Transport**: JSON for control and schema; Arrow IPC streams (decoded by Arrow JS) for result batches; server-sent events for progress, read through `fetch` and resumable by event ID; an endpoint to cancel a running query.
  - Graph elements travel as one Arrow element-stream schema whose rows are `node`, `edge`, `more` (a capped node's remaining neighbors, with a paging cursor), or `group` (a coarsened group).
  - Node, relationship, and path values inside query results are tagged with the Arrow extension types `hopgraph.node`, `hopgraph.relationship`, and `hopgraph.path`.
- **Server stack**: hyper 1 with hyper-util on a single-threaded tokio runtime in a dedicated thread, with a small hand-written router and a `Content-Length` check before reading a body ([decision 0005](decisions/0005-http-stack.md)). Engine work never runs on that thread: jobs run on the morsel scheduler, and response bodies pull from them through a bounded channel.
- **Security**: Binds `127.0.0.1` on a random free port. Every request needs a per-session token: the launch URL carries it in the fragment, which browsers never send to servers, and the app then sends it as `Authorization: Bearer`. There are no cookies, so cross-site requests have no ambient credential. The server also checks the `Host` header (against DNS rebinding) and any `Origin` header. Binding another interface requires an explicit flag and prints a warning.
- **Read-only by default**: Actions that change a bundle are available only when the explorer is started with `--allow-writes` / `db.ui(allow_writes=True)` in a read-write session. These are the ingest screen on an existing bundle, `write`-mode algorithms, `materialize`, and `refresh`. Ingesting into a temporary or new, empty database is always allowed.

### 7.2 Features (0.1)

- **Overview**: Labels, relationship types (with directedness), property schemas, counts, degree distributions, component sizes. These are aggregate views that work at any scale.
- **Entry points**: Search by logical ID (an ID-index lookup) or by property value (an equality or prefix match run as a SIMD column scan, with progress and cancellation; a full-text index is post-1.0, PLAN T2). Start from a Cypher query, or from a sample (random, or top-k by degree or by a `mutate` column).
- **Exploration**: Click to expand neighbors, filtered by relationship type and direction. Supernodes are capped (top-k by degree, weight, or property, with a "+N more" aggregate node and paging).
- **Rendering**: WebGL node-link view with GPU force layout, budgeted at a configurable maximum of visible elements (default 50,000). The server enforces the budget: each request carries the number of elements the client already shows, and the server sends at most the budget minus that number, so a query can't send the browser more than it can draw.
- **Encodings**: Color, size, and filter by any property or algorithm result (e.g. community from Louvain, size from PageRank).
- **Algorithms**: Launch any algorithm on the current projection. Its `estimate` is shown first; results then arrive as `mutate` columns for encoding, or as `write` results under the rules in §7.1.
- **Coarsened view**: Collapse nodes by any categorical column (e.g. a Louvain community) into group nodes sized by member count, with edges weighted by inter-group edge counts. Drilling into a group expands its members within the element budget. It gives a whole-graph picture at any scale.
- **Query workspace**: Cypher editor with history, a result table synced with the graph view, and a profile view of the executed plan.
- **Ingest screen**: Lists server-side directories to pick inputs, shows a sniffed spec for review and edit, then runs ingest with progress, subject to the write rules in §7.1.
- **Exports**: Selection or result to CSV, Parquet, GEXF, GraphML; selection back to Python (`db.ui_selection()`).

### 7.3 Frontend Constraints

- TypeScript; the renderer is cosmos.gl (the MIT package `@cosmos.gl/graph`, never the CC-BY-NC `@cosmograph/cosmos`), behind a renderer interface with sigma.js as the fallback ([decision 0007](decisions/0007-graph-renderer.md)). It is the only candidate that held 60 fps at the element budget on a 2012 integrated GPU, and its force layout runs on the GPU. Labels are an overlay.
- Asset budget: under 2 MB compressed.
- No frontend build tooling or Node runtime is needed by users; it is a release-time step only.

---

## 8. Knowledge-Graph Track (post-1.0)

These features reuse the core (multi-label catalog, edge properties, `MERGE`, secondary indexes, algorithms) and are sequenced after 1.0 in PLAN.md.

### 8.1 Semantic Bridge: Graph + Vector

- **Vector index**: Any node may have an embedding feature column, indexed by HNSW (flat exact search for small collections or explicit exact search). The index shares physical IDs with the topology, so hybrid queries need no ID join.
- **`VectorSearch` operator**: `VectorSearch(index, query_vector, k)` emits a morsel of node IDs plus a score column straight into `Filter`, `Expand`, and `Project`. It becomes one more entry point for the CBO.
- **Pre- vs. post-filtering**: A property-filter selection can be passed into the search as an allowed set, or applied afterwards; the cost model decides.
- **Weighted semantic expansion**: Relationships carrying salience/confidence edge properties let expansion across taxonomies weight or prune by them.

```cypher
CALL hopgraph.vector.search('Chunk.embedding', $prompt_vec, 5) YIELD node AS c, score
MATCH (c)-[m:MENTIONS]->(e:Concept)-[:broader*0..2]->(t:Concept)
WHERE m.salience > 0.5
RETURN t.prefLabel, max(score * m.salience) AS relevance
```

### 8.2 Entity Resolution Primitives

Linking duplicate records to a **Master Entity (golden record)** without O(N²) comparison:

- **Blocking-key indexes**: Secondary hash indexes (§1.6) on derived blocking keys restrict comparisons to candidates in the same block.
- **Vectorized string functions**: Normalization (case folding, Unicode NFKC, punctuation/whitespace stripping) and Jaro-Winkler similarity run as SIMD kernels over Arrow string columns and can be called from Cypher.

```mermaid
flowchart LR
  N[Normalize] --> B[Derive + index blocking key]
  B --> C[Compare pairs within block]
  C --> S["Write SAME_AS (confidence)"]
  S --> W[WCC over SAME_AS]
  W --> M[MERGE golden record per cluster]
```

### 8.3 GraphRAG Grounding

- **Semantic anchoring**: Vector search finds starting nodes; graph expansion gathers related context.
- **Ontology-driven NLG**: Each relationship type's direct/inverse phrasing turns edges into sentences: `(a)-[:ACTED_IN]->(m)` reads *"a is in the cast of m"* or *"m featured a"*. The Context Generator formats subgraphs and paths as structured markdown for prompts.
- **NL-to-Cypher**: Schema introspection output (labels, relationship types with endpoint labels and directedness, property keys and types, phrasing) is serialized as prompt context.

### 8.4 RDF / SKOS Import

RDF is an **interchange format**, not a storage model. A lightweight importer (similar to Neo4j's `n10s`) loads standard ontologies (SKOS, OWL, Schema.org, WordNet):

- Turtle and N-Triples input.
- IRIs become nodes keyed by a `uri` property under a uniqueness constraint; import uses `MERGE` semantics, so re-imports are idempotent.
- `rdf:type` becomes labels; literals become typed properties (language-tagged where present); object properties become relationships typed by predicate, with a configurable namespace prefix.
- SKOS: `skos:Concept` becomes a label; `broader` and `related` become relationships (`narrower` is the inverse of `broader` and is not stored twice); `prefLabel` and `altLabel` become properties.

---

## 9. The Execution Flow (How a Query Works)

1. **Plan**: The optimizer turns the query into a pipeline (`Scan | IdLookup | IndexLookup → Filter → Expand → Project`) and picks the cheapest entry point.
2. **Scan**: Label bitsets, SIMD column filters, an index, or a pushed-down Parquet scan produce the starting morsels of node IDs.
3. **Traverse**: Morsels are pushed to the relevant partitions of the CSR topology; supernodes are split across cores, and neighbor lists stay factorized until output (§3.7). Cyclic patterns close with `Intersect`.
4. **Fetch**: Properties of surviving rows are read by offset (native, Arrow, `.npy`, stored `.npz`) or through the page cache (Parquet) (§1.3).
5. **Output**: Arrow batches go to Python without a copy, to the CLI as a table, or to the browser as an Arrow IPC stream.

---

## 10. Module Outline

A Rust workspace of crates with high cohesion and low coupling, plus the Python package and the web app.

| Crate / package | Contents |
| :--- | :--- |
| `hopgraph-core` | Types, ID width generics, Roaring/bitset utilities, catalog, statistics, errors, settings, the work-stealing pool that queries, algorithms, and ingest share (§3.3A), extension registry; the OS file layer under the VFS (read-only maps with access hints, positioned reads with read-ahead, free memory), which the extension host's `file_map` also uses |
| `hopgraph-storage` | Bundle, manifest, and generation writes; VFS (mmap with access hints and positioned-read scans per platform, in-memory backend, object-store backend for remote URLs); topology (Static partitions, encoding, Delta Tier); property columns (native, virtual, segments, patches); ID index with namespaces; dump and restore |
| `hopgraph-ingest` | Sniffer; readers (delimited text, JSON Lines, Parquet, Arrow, `.npy`/`.npz`, compression, remote); Kùzu export translation; ingest spec; ID resolution; out-of-core CSR builder and append merge; rejects; `LOAD FROM` row scans |
| `hopgraph-compute` | SIMD kernels (decode, filter, sorted-list intersection), traversal kernels, spillable hash tables and sort |
| `hopgraph-query` | Cypher parser (including Kùzu-dialect forms), binder, function library, logical planner, cost-based optimizer, plan cache |
| `hopgraph-runtime` | Push pipeline over factorized batches and physical operators, run as morsels on core's pool, with cancellation and progress |
| `hopgraph-graph` | Algorithms and their five modes, memory estimation, projections (masks, derived types, edge splits), decoded cache, neighborhood aggregation, samplers, generators, PyG backend service, exporters |
| `hopgraph-txn` (1.0) | WAL, single-writer MVCC, tombstones, checkpoint, compaction |
| `hopgraph-index` (1.0) | Secondary hash indexes |
| `hopgraph-capi` | C ABI and Arrow C Data/Stream exports |
| `hopgraph-server` | HTTP server, API, embedded web assets |
| `hopgraph-cli` | `hopgraph` binary and REPL |
| `hopgraph-testkit` | Test infrastructure, a dev-dependency only: corpus runner, neighbor-list oracle, crash-injection harness (crash points in core compile to nothing outside tests) |
| `python/hopgraph` | ctypes bindings, Arrow PyCapsule results, default connection, fluent API, PyG `FeatureStore`/`GraphStore`, datasets, ecosystem exports |
| `web/` | TypeScript explorer app |

Knowledge-graph track additions (post-1.0): `hopgraph-vector` (HNSW, flat), string-similarity kernels in `hopgraph-compute`, an RDF importer in `hopgraph-ingest`, and grounding in `hopgraph-graph`.

## 11. Milestones

See [PLAN.md](PLAN.md).
