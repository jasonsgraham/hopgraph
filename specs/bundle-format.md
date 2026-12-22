# Bundle format

- **Status**: v0 (M0-40). The topology and ID-index encodings are fixed from the M0-35 topology layout study and the M0-36 I/O mode study ([Binary files](#binary-files))
- **Owner**: STOR
- **Issue**: #10 (M0-12); finalized in #30 (M0-40)
- **Architecture sections**: §1.0 (the bundle), §1.1–§1.2 (topology, IDs), §1.4 (properties, attached files), §1.5 (catalog), §1.7 (data structures), §5 (WAL, checkpoint), §6.7 (dump, restore, rebuild)

## Scope

This spec defines a bundle's on-disk layout: its directory entries, the root `MANIFEST`, per-generation manifests, file naming, the generation-write protocol, reclamation of old generations (including Windows), checksums and fingerprints, the `LOCK` and its holder reporting, the supported filesystems, and the version rule.

It also fixes the byte encodings of the topology partition files (directory, neighbors, edge IDs) and of the persisted `physical_of` hash table ([Binary files](#binary-files)), as measured by the topology layout study ([M0-35](../bench/studies/topology-layout.md)) and the I/O mode study ([M0-36](../bench/studies/io-mode.md)). The WAL segment format belongs to M7 (1.0); this spec only reserves `wal/` and the manifest fields that point into it. The `catalog.json` and `stats.arrow` field lists are drafted with the M1 implementation (open question 5).

## Specification

### Directory layout

A bundle is a directory, conventionally named `<name>.hop/`:

| Entry | Kind | Written by | Contents |
| :--- | :--- | :--- | :--- |
| `MANIFEST` | file, 4096 bytes | Generation writes | Two slots naming the current generation ([Root manifest](#root-manifest)) |
| `LOCK` | file | Read-write opens | Writer lock and holder record ([Locking](#locking)) |
| `gen-<N>/` | directory | The generation write that created generation N | Files new in generation N, and `manifest.json` |
| `wal/` | directory | Transactions (1.0) | WAL segments since the generation's checkpoint |
| `tmp/` | directory | Read-write sessions | Spill files, in per-session subdirectories ([settings.md](settings.md#temp_directory)) |
| `rejects/` | directory | Ingest with `on_error: skip` | `rejects/gen-<N>/<input name>.csv` ([ingest-spec.md](ingest-spec.md#options)) |

- `<N>` is the generation number in decimal without leading zeros, starting at `0`.
- Readers ignore every other entry, including `.DS_Store` and `._*` files that macOS writes on non-Apple filesystems. Writers never delete entries they don't own.
- `tmp/` and `rejects/` are outside every generation: they aren't listed in manifests or checksummed, and copying a bundle without them loses nothing but rejects.
- A bundle must be copied or moved as a whole directory, while no process has it open.

### File naming

Every path inside a generation is built only from lowercase ASCII letters, digits, `-`, `.`, and `/`, and is at most 120 bytes long relative to the bundle root. Labels, relationship types, namespaces, and properties are referred to by numeric IDs that the catalog maps to names. This keeps bundles valid on case-insensitive filesystems (APFS default, NTFS, exFAT), on Windows, and under Windows' 260-character path limit for bundles at reasonable depths, whatever names the data uses.

| Path in `gen-<N>/` | Kind | Contents |
| :--- | :--- | :--- |
| `manifest.json` | `generation_manifest` | The generation's file list ([Generation manifest](#generation-manifest)) |
| `catalog.json` | `catalog` | Labels, relationship types, namespaces, properties, and their IDs (architecture §1.5, §1.7E) |
| `stats.arrow` | `stats` | Planner statistics |
| `attached.json` | `attached_registry` | Attached files ([Attached files](#attached-files)) |
| `topology/<t>-<d>.dir` | `topology_directory` | Dense offsets or sparse directory of type ID `t`, direction `d` ∈ `out`, `in`, `both` |
| `topology/<t>-<d>.nbr` | `topology_neighbors` | Encoded neighbor lists |
| `topology/<t>-<d>.eid` | `topology_edge_ids` | Edge IDs, when stored (architecture §1.1) |
| `ids/<ns>/logical_of.arrow` | `id_logical_of` | Physical → logical IDs of namespace `ns` (dictionary path, or the compact array after `reorder`) |
| `ids/<ns>/physical_of.idx` | `id_physical_of` | Logical → physical hash table (dictionary path) |
| `ids/<ns>/absent.roaring` | `id_absent` | Unused IDs on the dense-integer path |
| `nodes/<p>-<s>.arrow` | `node_column` | Segment `s` of node property ID `p`: uncompressed Arrow IPC file |
| `edges/<p>-<s>.arrow` | `edge_column` | Segment `s` of edge property ID `p` |
| `nodes/<p>-<s>.patch` | `node_patch` | Persisted writes over a virtual column (1.0) |
| `labels/<l>.roaring` | `label_bitset` | Node physical IDs carrying label ID `l` |
| `tombstones/nodes.roaring`, `tombstones/edges.roaring` | `tombstones` | Deleted IDs (1.0) |
| `specs/<k>.hopspec.json` | `ingest_spec` | The `k`-th ingest spec applied to this bundle (resolved form, canonical JSON; [ingest-spec.md](ingest-spec.md#serialization)), `k` from 1 |
| `indexes/<i>.idx` | `secondary_index` | Secondary index `i` (1.0) |

Formats fixed by this spec:

- **Arrow IPC files** use the IPC *file* format (not the stream format), with no compression, every buffer 64-byte aligned, and one record batch per file, so a column segment maps as one contiguous array.
- **Roaring bitsets** use the portable Roaring serialization format (32-bit for u32 IDs; the 64-bit portable extension for u64 IDs), readable by CRoaring and roaring-rs.
- **JSON files** are UTF-8, canonical as in ingest-spec.md (sorted map keys, 2-space indent, LF, trailing newline).

The encodings of `.dir`, `.nbr`, `.eid`, and `physical_of.idx` are defined in [Binary files](#binary-files). The `stats.arrow` and `catalog.json` field lists are drafted with the M1 implementation (open question 5).

### Binary files

`.dir`, `.nbr`, `.eid`, and `physical_of.idx` share one framing: a 64-byte header, then data sections, each starting at an offset that is a multiple of 64 from the start of the file. All integers are little-endian. A node ID or an edge ID is stored at the bundle's width from the generation manifest (`node_id_width`, `edge_id_width`: 32 or 64 bits). Physical IDs are below 2^63.

The format doesn't depend on `io_mode`. Every array is in place for mapping, and every list or block is a contiguous byte range, so it can be fetched with one positioned read. Access hints, such as random access for neighbor lists and read-ahead for a frontier, are the engine's business (architecture §1.3), not the file's.

#### Header

| Offset | Size | Field | Meaning |
| ---: | ---: | :--- | :--- |
| 0 | 8 | `magic` | ASCII `HOPGFILE` |
| 8 | 2 | `kind` | u16: `1` `topology_directory`, `2` `topology_neighbors`, `3` `topology_edge_ids`, `4` `id_physical_of` |
| 10 | 2 | `layout_version` | u16, `1` |
| 12 | 1 | `encoding` | u8, per kind (below) |
| 13 | 1 | `node_id_width` | u8, `32` or `64` |
| 14 | 1 | `edge_id_width` | u8, `32` or `64` |
| 15 | 1 | `offset_width` | u8, `32` or `64`: the width of entry offsets in a `.dir`; `0` in other kinds |
| 16 | 8 | `count_a` | u64, per kind |
| 24 | 8 | `count_b` | u64, per kind |
| 32 | 8 | `count_c` | u64, per kind |
| 40 | 8 | `section_b` | u64, the byte offset of the second data section; `0` when there is one section |
| 48 | 4 | `owner_id` | u32: the relationship type ID for topology files, the namespace ID for `physical_of.idx` |
| 52 | 1 | `owner_detail` | u8: the direction for topology files (`0` `out`, `1` `in`, `2` `both`); the key type for `physical_of.idx` (below) |
| 53 | 3 | reserved | zero |
| 56 | 8 | `header_checksum` | u64, XXH3-64 of bytes 0–55 |

A reader opening a file lazily checks the magic, the checksum, that `kind`, `owner_id`, and `owner_detail` match the path it opened, that the widths match the generation manifest, and that the file size matches the sections the counts imply. A mismatch fails with `bundle_corrupt`, naming the file. An unknown `layout_version` or `encoding` fails with `bundle_format_unsupported`.

The first data section starts at byte 64.

#### Topology: directory (`.dir`)

`count_a` is the namespace's node count V (the length of the physical ID space, including tombstoned IDs) and `count_b` is the partition's entry count E. `offset_width` is 32 when E < 2^32, else 64. Node u's entries are positions `[start(u), end(u))` of the `.nbr` and `.eid` files of the same partition.

- **Dense** (`encoding` 0): V + 1 offsets at `offset_width`; `start(u)` = `offsets[u]`, `end(u)` = `offsets[u + 1]`. `count_c` = 0.
- **Sparse** (`encoding` 1): `count_c` = S, the number of nodes with at least one entry. Section 1 holds their IDs, ascending, at `node_id_width`. Section 2 (`section_b`) holds S + 1 offsets at `offset_width`, the entries of `ids[i]` being `[offsets[i], offsets[i + 1])`. A node is found by binary search; a node not listed has no entries.

A writer uses the sparse form when its data would take at most a quarter of the dense form's, which is the case for rare relationship types over many nodes (architecture §1.1). Readers accept either form for any partition.

#### Topology: neighbors (`.nbr`)

`count_b` is E. Each node's neighbors are sorted ascending; a multigraph's repeated neighbors are adjacent. Lists are concatenated in node order.

- **Fixed** (`encoding` 0, the `fixed` topology encoding): E neighbor IDs at `node_id_width`. `count_c` = 0. Node u's list is `nbr[start(u)..end(u)]`. This is GAPBS's layout (M0-35 finding 7).
- **Compressed** (`encoding` 1, the `compressed` topology encoding; `packed` in M0-35): blocked delta and bit-packing, the format M0-35 measured:
  - **Blocks.** The entry stream is cut into blocks of 128 entries, so low-degree nodes share blocks. `count_c` = B = ⌈E / 128⌉. The last block is padded with zero gaps.
  - **Gaps.** Each entry is stored as a gap. An entry at the start of a block stores 0; its value is the block header's `first`. Any other entry that starts a node u's list stores `zigzag(v − u)`, with `zigzag(d) = (d << 1) XOR (d >> 63)` on i64. Every remaining entry stores `v − previous`, which is ≥ 0 because lists are sorted.
  - **Block headers.** Section 1 holds B headers of 16 bytes: `first` (u64, the absolute ID of the block's first entry), then a u64 whose low 56 bits are `word_off` (the block's first word in section 2) and whose high 8 bits are `bits` (the block's gap width: the fewest bits that hold its largest gap, 0 to `node_id_width`).
  - **Words.** Section 2 (`section_b`) holds the packed gaps in words of `node_id_width` bits (W). A block takes 4 × `bits` words and stores its 128 gaps in four interleaved lanes, as in BitPacker4x: gap 4k + j (k = 0..31, lane j = 0..3) occupies bits [k·`bits`, (k + 1)·`bits`) of lane j's bit stream. Bit p of lane j's stream is bit (p mod W) of word 4·⌊p / W⌋ + j. A lane-word unpack is therefore one shift-and-mask on four adjacent words: one 128-bit SIMD operation for W = 32.
  - **Reading node u's list.** Find block ⌊start(u) / 128⌋ and decode it. Then: the entry at `start(u)` is `first` if it starts the block, otherwise u + unzigzag(gap). Each further entry adds its gap to the previous one, continuing into following blocks, where a block-start entry takes `first` instead. Earlier nodes' entries in a shared block are never needed.

  A writer asked for `compressed` writes a partition `fixed` instead when the compressed file wouldn't be smaller (architecture §1.1). The encoding is per file, so a bundle can mix them. Ingest writes `fixed` unless the ingest spec's `topology_encoding` asks for `compressed`, which is meant for topologies that approach `memory_limit` ([decision 0009](../decisions/0009-topology-encoding.md)).

#### Topology: edge IDs (`.eid`)

`encoding` 0. `count_b` is E. The file holds E edge IDs at `edge_id_width`, aligned entry for entry with the partition's `.nbr`. Edge IDs aren't sorted, so they are stored plainly (architecture §1.1). Whether a partition has an `.eid` at all follows architecture §1.1's table; without one, an `out` entry's edge ID is the type's base plus the entry's position.

In `.nbr` and `.eid`, as in `.dir`, `count_a` is V; `count_c` is 0 unless stated above.

#### ID index (`ids/<ns>/physical_of.idx`)

Only the dictionary path (architecture §1.2) writes this file; the dense-integer path has none. It maps a logical ID to its physical ID without loading the table into memory.

- `encoding` 0: open addressing with linear probing. `count_a` is the number of logical IDs N; `count_c` is the capacity C, a power of two with C ≥ 2N and C ≥ 64.
- `owner_detail` is the key type, matching the namespace's ID column: `1` integer (i64), `2` string, `3` UUID. The key's **canonical bytes** are 8 bytes of i64 little-endian, the UTF-8 bytes, or the 16 bytes of the UUID in RFC 9562 order, respectively.
- **Slots.** C slots of two `node_id_width` words: `tag`, then `physical`. An empty slot has `physical` with every bit set and `tag` 0. Keys aren't stored: `logical_of` already holds them.
- **Lookup.** Let h = XXH3-64(canonical bytes, seed 0). The tag is h's high 32 bits for 32-bit IDs, or all of h for 64-bit ones. Probe slots i = h mod C, i + 1, … (wrapping) until an empty slot, which means not found. A slot whose tag matches is a hit only if `logical_of[physical]` equals the key.
- **Writing.** Keys are inserted in physical ID order, so the file's bytes are deterministic for a given ID assignment. Deleted (tombstoned) IDs stay in the table; lookups filter them through the tombstone bitset.

Size: C slots of 8 bytes (u32 IDs) or 16 bytes (u64 IDs), with 2N ≤ C < 4N once N ≥ 32, so 16–32 or 32–64 bytes per logical ID.

### Generations and file references

- A generation is complete and immutable once committed. Its `manifest.json` lists **every** file the generation consists of, including files written by earlier generations.
- A generation write puts only new files in `gen-<N>/`. Unchanged files are **referenced** in place by their path under an older `gen-<M>/`; they are never copied, hard-linked, or moved. References work on every filesystem, including exFAT and FAT32, which have no hard links.
- Consequently a file lives in the directory of the generation that wrote it for as long as any live generation references it, and reclamation is per file, not per directory.
- `specs/` carries forward the same way: generation N's manifest lists every earlier `specs/<k>.hopspec.json` by reference, plus its own new ones.

### Root manifest

`MANIFEST` is a 4096-byte file with two 2048-byte slots at offsets 0 and 2048. Each slot holds a commit record:

| Offset | Size | Field | Meaning |
| ---: | ---: | :--- | :--- |
| 0 | 8 | `magic` | ASCII `HOPGRAPH` |
| 8 | 4 | `format_version` | u32 little-endian ([Versioning](#versioning)) |
| 12 | 4 | `slot_version` | u32, `1` (layout of this record) |
| 16 | 8 | `generation` | u64 |
| 24 | 8 | `commit_counter` | u64, incremented by every commit; the higher valid counter wins |
| 32 | 16 | `manifest_checksum` | XXH3-128 of `gen-<generation>/manifest.json` |
| 48 | 8 | `manifest_size` | u64, bytes of that file |
| 56 | 8 | `committed_at` | i64, Unix time in microseconds |
| 64 | 1968 | reserved | zero |
| 2032 | 16 | `slot_checksum` | XXH3-128 of bytes 0–2031 of the slot |

- **Reading**: read all 4096 bytes; a slot is valid if its magic and `slot_checksum` match; the current generation is the valid slot with the higher `commit_counter`. No valid slot fails with `bundle_corrupt`.
- **Writing**: a commit overwrites the slot that is *not* current, in place, then flushes. A torn or interrupted slot write is detected by its checksum, and the other slot still names the previous generation.
- Slots make the commit atomic without relying on atomic rename, which exFAT, FAT32, and some network filesystems don't guarantee across power loss, and without replacing the file, which Windows can block while another process has it open.

### Generation manifest

`gen-<N>/manifest.json`, canonical JSON:

| Field | Type | Meaning |
| :--- | :--- | :--- |
| `format_version` | integer | Same as the root slot's |
| `generation` | integer | N |
| `parent_generation` | integer or `null` | The generation this one was derived from; `null` for generation 0 |
| `created_at` | string | RFC 3339 UTC timestamp |
| `writer` | object | `{"hopgraph_version", "os", "arch"}` of the writing process |
| `operation` | object | `{"kind", "summary"}`; `kind` is `create`, `ingest`, `append_ingest`, `materialize`, `refresh`, `algorithm_write`, `derived_type`, `edge_split`, `generator`, `checkpoint`, or `compaction` (architecture §1.0) |
| `required_features` | array of strings | Features a reader must understand to open this generation (e.g. `"patches"`, `"wal"`); empty in v0 ([Versioning](#versioning)) |
| `node_id_width`, `edge_id_width` | `32` or `64` | Physical ID widths, fixed at the first ingest (architecture §1.1) |
| `counts` | object | `{"nodes", "edges"}`, including tombstoned IDs |
| `wal` | object or `null` | `{"checkpoint_lsn"}`, the WAL position this generation's state includes (1.0); `null` before 1.0 |
| `files` | array | One entry per file, sorted by `path` |

Each `files` entry:

| Field | Type | Meaning |
| :--- | :--- | :--- |
| `path` | string | Relative to the bundle root, e.g. `gen-3/topology/0-out.nbr` |
| `kind` | string | A kind from the [File naming](#file-naming) table |
| `size` | integer | Bytes |
| `xxh3_128` | string | 32 lowercase hex digits: XXH3-128 of the whole file |

A generation with no data (a new, empty bundle) lists only `catalog.json`.

### Opening

1. Resolve the path. If it doesn't exist, a read-write open creates the directory and commits generation 0 (`operation.kind: create`). A read-only open of a missing path fails with `bundle_not_found`.
2. If the directory exists without `MANIFEST`: when empty (ignoring `.DS_Store` and `._*`), a read-write open initializes it as in step 1; otherwise both modes fail with `not_a_bundle`.
3. A read-write open acquires the writer lock ([Locking](#locking)); failure is `bundle_locked`.
4. Read `MANIFEST` and pick the current generation. Check `format_version` ([Versioning](#versioning)).
5. Pin the generation ([Pins](#pins)), then read `gen-<N>/manifest.json`, check its size and `manifest_checksum`, and check `required_features`. A mismatch fails with `bundle_corrupt`.
6. Read `catalog.json` and `attached.json`, and check every attached file's fingerprint ([Attached files](#attached-files)). A changed file disables its virtual columns and is reported with `attached_file_changed`; the open still succeeds.
7. A read-write open then deletes stale `tmp/` session directories and leftover uncommitted `gen-<M>/` directories (M greater than the current generation), and runs reclamation.

Data files are opened and mapped lazily. Opening never reads or checksums them, so it stays instant (architecture §1.3).

### Generation-write protocol

A generation write (ingest, append ingest, `materialize`, `refresh`, `write`-mode results, persisted derived types and splits, generator output, checkpoint, compaction; architecture §1.0) runs with the writer lock held:

1. Let C be the current generation and N = C + 1. If `gen-<N>/` exists, it is debris from a crashed write: delete it.
2. Create `gen-<N>/` and write each new file. Compute each file's XXH3-128 while writing it, and flush each file once complete.
3. Write `gen-<N>/manifest.json`: C's file list, minus files this operation replaces or removes, plus the new files. Flush it, then flush the `gen-<N>/` directory and the bundle root directory (on filesystems where directories can be flushed).
4. Overwrite the non-current `MANIFEST` slot with generation N, `commit_counter` one higher than C's slot, the manifest's checksum and size. Flush `MANIFEST`.
5. **Commit point**: once step 4's flush returns, generation N is current and the operation reports success.
6. Pin N for the writing session, release the session's pin on C, and run reclamation.

"Flush" means `fcntl(F_FULLFSYNC)` on macOS (plain `fsync` there doesn't flush the drive cache), `fsync` on Linux and other Unix systems, and `FlushFileBuffers` on Windows. Directory flushes use `fsync` on a directory descriptor where supported; Windows has none, and NTFS metadata journaling covers it.

| Crash during | State after restart |
| :--- | :--- |
| Steps 1–3 | `MANIFEST` still names C. `gen-<N>/` is debris, deleted by the next read-write open |
| Step 4 | The slot being written is invalid or still holds an older generation; the other slot names C |
| After step 4's flush | N is current and complete, because every file it lists was flushed in steps 2–3 |
| Step 6 | N is current; files reclamation didn't delete are deleted by a later reclamation |

Cancelled operations stop before step 4 and delete `gen-<N>/` themselves.

### Pins

A **pin** keeps a generation's files alive while a snapshot uses them.

- Within a process, sessions and snapshots pin generations through an in-memory reference count. Each process holds at most one OS-level pin per generation.
- Across processes, the OS-level pin is a **shared** advisory lock on `gen-<N>/manifest.json`: `flock(LOCK_SH)` on Unix, `LockFileEx` without `LOCKFILE_EXCLUSIVE_LOCK` on Windows, taken through a descriptor the process keeps open until its last snapshot of N closes.
- After taking the lock, the process checks that the path still names the file it locked (same device and inode on Unix; on Windows an open file can't be deleted). If it doesn't, the generation was reclaimed between reading `MANIFEST` and pinning, and the open restarts from step 4.

### Reclamation

Only the writer (the process holding the writer lock) deletes generation files. It reclaims after every commit, after a read-write open, and when a session in its process closes a snapshot.

1. For every generation G below the current one that still has a `gen-<G>/manifest.json`, try an **exclusive** non-blocking lock on that file through a new descriptor (one the process doesn't already use for a pin of its own). Success means no process pins G; keep the lock until the end of reclamation, so no reader can pin G meanwhile. Failure means G is pinned.
2. The live set is every `files` path of the current generation and of every pinned generation, plus those generations' `manifest.json` files.
3. Delete every file under `gen-*/` that isn't in the live set, deleting each unpinned generation's `manifest.json` last. Then remove empty `gen-*/` directories and release the locks.

Deletion failures are expected on Windows, where a file can't be deleted while any process has it mapped or open. The writer uses POSIX-semantics deletion (`FILE_DISPOSITION_FLAG_POSIX_SEMANTICS`) where available, and otherwise leaves the file for a later reclamation; every reclamation retries everything not yet deleted. `hopgraph verify` reports the bytes awaiting reclamation.

Result: with no other process attached, the bundle holds only the current generation's files after each commit. A generation pinned by a reader survives until the reader closes it and the writer next reclaims (PLAN M1 acceptance).

### Locking

At most one read-write process opens a bundle at a time; any number of read-only processes may open it at the same time, alongside it or not. Readers see the generation that was current when they opened (or when they refresh their snapshot) and pin it.

- The **writer lock** is an exclusive, non-blocking advisory lock on `LOCK`: `flock(LOCK_EX | LOCK_NB)` on Unix and `LockFileEx(LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY)` on Windows. `LOCK` is created if missing and never deleted. Read-only opens don't touch it. The OS releases it when the process exits, so a crash never leaves a bundle locked.
- After acquiring the lock, the writer truncates `LOCK` and writes its **holder record**, a single JSON line: `{"pid", "program", "hostname", "user", "started_at", "hopgraph_version"}`. `program` is the executable name with its first argument when it is an interpreter (e.g. `python3 train.py`).
- A process whose lock attempt fails reads the holder record and fails with `bundle_locked`, naming the holder and suggesting `read_only=True` or `db.ui()` in the holding session (architecture §1.0). A record whose `hostname` differs from the local host is reported as such.
- Within one process, a second read-write session on the same bundle shares the process's writer lock and catalog; generation writes from either are serialized by an in-process writer mutex.

Locks are advisory: tools that ignore them (`rm`, file sync clients) can still damage a bundle.

### Filesystems

| Filesystem | Read-write | Read-only | Notes |
| :--- | :--- | :--- | :--- |
| APFS, HFS+, ext4, XFS, Btrfs, ZFS, NTFS, ReFS | Supported | Supported | |
| exFAT, FAT32 | Supported | Supported | No hard links (unused) and no metadata journaling; the slot design keeps commits atomic. FAT32's 4 GiB file limit fails large columns with `file_too_large` |
| NFS, SMB, other network filesystems | Unsupported: open fails with `filesystem_unsupported` unless `HOPGRAPH_ALLOW_NETWORK_FS=1` | Supported | Advisory locks and mmap coherence are unreliable across clients |

Filesystem type is detected with `statfs` (Unix) or `GetVolumeInformation` (Windows) on open.

### Checksums and verification

- Every manifest `files` entry carries the XXH3-128 of the whole file, computed by the writer while writing.
- Open verifies only the root slot and `manifest.json` (keeping instant open). Pages aren't checksummed on access, because mmap offers no hook (architecture §1.0).
- `hopgraph verify <bundle>` checks every live file's size and checksum, the root slots, that every manifest path exists, and that no unreferenced files remain; mismatches are reported as `file_checksum_mismatch` and `file_missing`. Checkpoint (1.0) verifies the files it writes before committing.

### Attached files

`attached.json` lists every external file the generation's virtual columns read:

| Field | Type | Meaning |
| :--- | :--- | :--- |
| `id` | integer | Referenced by the catalog's virtual columns |
| `path` | string | Absolute path at attach time |
| `relative_path` | string or `null` | Path relative to the bundle root, when the file is on the same volume |
| `size` | integer | Bytes |
| `mtime` | string | RFC 3339 modification time, to the filesystem's precision |
| `fingerprint` | string | See below |
| `format` | string | `parquet`, `arrow`, `npy`, or `npz` |
| `member` | string or `null` | The `.npz` member |

**Fingerprint** (also used by ingest specs' `resolved_files`): `xxh3-128:` followed by 32 hex digits, the XXH3-128 of `u64le(size) ‖ first min(size, 1 MiB) bytes ‖ last min(size, 1 MiB) bytes`. It costs at most 2 MiB of reads for any file size, and covers Parquet footers and Arrow, `.npy`, and `.npz` headers.

On open the file is located by `relative_path` first, so a bundle moved together with its data still works, and by `path` otherwise. Its size, `mtime`, and fingerprint must all match, or its virtual columns become unavailable and the error names the file and suggests `refresh` (architecture §1.0). Edits that keep size, `mtime`, and the first and last MiB unchanged go undetected (open question 3).

### Versioning

- `format_version` is a u32 in every root slot and generation manifest. The first released format is `1`.
- **Before 1.0**: a release reads exactly the format versions it lists as supported, normally only its own. Any format change increments the version. Opening a bundle with another version fails with `bundle_format_unsupported`. The message names the HopGraph version that wrote it (from `writer.hopgraph_version`) and the fix: `hopgraph dump` with that version and `hopgraph restore` with this one, or `hopgraph rebuild` from the stored specs (architecture §6.7).
- **From 1.0**: a release reads every format version from 1.0 onward. Older ones are upgraded by `hopgraph migrate`; newer ones fail with `bundle_format_unsupported`, naming the version needed.
- `required_features` handles additions that don't need a new version: a writer lists a feature only when the generation uses it, and a reader that doesn't know a listed feature fails with `bundle_format_unsupported`, naming the feature.

### Errors

| Code | When | Message names |
| :--- | :--- | :--- |
| `bundle_not_found` | Read-only open of a missing path | The path; suggests `read_only=False` to create it |
| `not_a_bundle` | A non-empty directory without `MANIFEST`, or a file | The path |
| `bundle_locked` | The writer lock is held | Holder PID, program, host, start time; suggests `read_only=True` or `db.ui()` in the holder |
| `bundle_corrupt` | No valid root slot, or a manifest checksum or size mismatch | The file and both slots' states; suggests restoring from a copy |
| `bundle_format_unsupported` | Format version or required feature not supported | Found and supported versions, the writer's HopGraph version, the fix |
| `bundle_read_only` | A generation write in a read-only session | The operation; suggests reopening read-write |
| `file_missing`, `file_checksum_mismatch` | `verify`, or a lazily opened file is missing or the wrong size | The path and expected values |
| `attached_file_changed` | An attached file's size, mtime, or fingerprint differs | The file; suggests `refresh` |
| `filesystem_unsupported` | Read-write open on a network filesystem | The filesystem type; the override variable |
| `file_too_large` | A file exceeds the filesystem's size limit | The file, its size, the filesystem |

## Examples

A bundle after an ingest (generation 1) and a `materialize` (generation 2) that replaced one virtual column with a native one, with no other process attached:

```text
graph.hop/
├── MANIFEST
├── LOCK
├── gen-1/                       only files generation 2 still references
│   ├── attached.json
│   ├── ids/0/absent.roaring
│   ├── labels/0.roaring
│   ├── specs/1.hopspec.json
│   └── topology/0-out.dir, 0-out.nbr, 0-in.dir, 0-in.nbr
├── gen-2/
│   ├── manifest.json
│   ├── catalog.json             column 3 is now native
│   ├── stats.arrow
│   └── nodes/3-0.arrow
└── tmp/
```

Generation 2's manifest references `gen-1/topology/…`, `gen-1/ids/…`, `gen-1/labels/…`, `gen-1/specs/1.hopspec.json`, and `gen-1/attached.json`. Reclamation deleted `gen-1/manifest.json`, `gen-1/catalog.json`, and `gen-1/stats.arrow`, which nothing live references; `gen-1/` remains because live files are still in it.

The root slots after that commit:

| Slot | `generation` | `commit_counter` | State |
| :--- | ---: | ---: | :--- |
| 0 | 2 | 3 | Current |
| 1 | 1 | 2 | Previous; overwritten by the next commit |

A compressed `out` partition with 32-bit IDs, where node 0 links to `[100, 102, 105]`, node 1 to `[3, 7]`, and node 2 to nothing:

| File | Content after the 64-byte header |
| :--- | :--- |
| `0-out.dir` (dense, `offset_width` 32) | offsets `[0, 3, 5, 5]` |
| `0-out.nbr` section 1 | one block header: `first` = 100; `word_off` = 0 with `bits` = 3, i.e. the u64 `3 << 56` |
| `0-out.nbr` section 2 (byte 128) | 12 words: `[32, 2, 3, 4, 0, …, 0]` |

The gaps are 0 (the block's first entry), 2, 3, then 4 for node 1's first entry (`zigzag(3 − 1)`), then 4 (7 − 3), followed by 123 zero gaps of padding. The largest gap, 4, needs 3 bits. Lane 0 holds gaps 0 and 4 at bits 0 and 3 of word 0, which makes 32; lanes 1–3 hold 2, 3, and 4 in words 1–3. Reading node 1 decodes block 0 and starts at entry 3: 1 + unzigzag(4) = 3, then 3 + 4 = 7.

A lock conflict:

```text
>>> hopgraph.connect("graph.hop")
hopgraph.BundleLockedError: bundle_locked: graph.hop is open read-write in another process:
  PID 4127, python3 train.py, on this machine, since 2026-12-12 10:04:31.
Open it with hopgraph.connect("graph.hop", read_only=True), or start the explorer from that
session with db.ui().
```

## Open questions

1. ~~**Partition and ID-index encodings**~~: resolved in v0 ([Binary files](#binary-files)), from M0-35 and M0-36. Two follow-ups would change the encodings and bump `format_version`: a narrower compressed form (a separate width for list-start entries, patched frame-of-reference, or per-node blocks for hubs), only once it is measured to beat this one (M0-35); and changes M1's ID-lookup benchmarks show the hash table needs.
2. **Pinned-generation growth** (STOR): a long-lived reader pins its generation while many writes go by; every pinned generation keeps its replaced files. Should the writer warn above a size threshold? Decide in M1 with the reclamation tests.
3. **Fingerprint strength** (STOR, ING): the 2 MiB sampled fingerprint plus `mtime` misses rare in-place edits. Offer `hopgraph refresh --full` to hash whole attached files? Decide in M2.
4. **Holder liveness on other hosts** (STOR): a holder record from another host (a bundle on a shared disk) can't be checked for liveness. Network filesystems are unsupported for writing, so this only affects removable disks moved between machines while open; decide whether to report the record's age.
5. **Catalog and statistics formats** (STOR, QRY): `catalog.json` and `stats.arrow` field lists are drafted in M1 and frozen at v0.

## Differences from architecture.md

Resolved in architecture.md by M0-43 ([#33](https://github.com/jasonsgraham/hopgraph/issues/33)); kept as the record of what changed:

| Architecture | This spec | Resolution |
| :--- | :--- | :--- |
| §1.0: `MANIFEST` holds the format version, current generation, and per-file checksums, and is replaced by temp file, `fsync`, rename | `MANIFEST` is a two-slot commit record updated in place; per-file checksums live in `gen-<N>/manifest.json` | Update §1.0's table and the atomic-switch wording |
| §1.0: unchanged files are "hard-linked or referenced"; `specs/` is "hard-linked" forward | Always referenced, never hard-linked (exFAT and FAT32 have no hard links) | Update §1.0 |
| §1.0 entries omit `tmp/` and `rejects/` | Both reserved, outside generations | Add to §1.0 (also listed in settings.md and ingest-spec.md) |
| §1.0 `LOCK`: "one read-write process, or any number of read-only processes" | One read-write process plus any number of read-only processes at the same time, each pinning its generation | Reword §1.0 and §5.1 |
| §1.0 reclamation: "once no open snapshot references it" | Per-file reclamation by the writer, with cross-process pins as shared locks on generation manifests | Add the mechanism to §1.0 |
| §1.0 integrity: "a checksum per file" | XXH3-128 per file; attached-file fingerprint defined as sampled XXH3-128 | Name the algorithm in §1.0 |
| §1.0 says nothing on filesystems | Network filesystems unsupported for writing; FAT32 file-size limit | Add a sentence to §1.0 |
| §1.1 "Each block header records its first neighbor ID and bit width"; example stores block-relative deltas | Headers also record the block's word offset. A list's first entry is `zigzag(v − u)` relative to its source node, so lists can start mid-block; gaps are packed in four interleaved lanes of ID-width words | Update §1.1's encoding bullets and example |
| §1.1 "Edge IDs … are bit-packed to the bundle's ID width without delta encoding" | A plain array at the edge-ID width | Reword §1.1 |
| §1.2 `physical_of`: "a memory-mapped on-disk hash table" | Linear probing over (tag, physical ID) slots, keys confirmed through `logical_of`, XXH3-64 | Name the structure in §1.2 |
| §1.3 topology specs: "Encoding: Blocked delta + bit-packing with skip headers; fixed-width fallback" | Both encodings are first-class (per file), and the default is M0-41's `topology_encoding` decision | Update the table after M0-41 |
| §1.3 "All arrays 64-byte aligned" | Every data section starts at a multiple of 64 bytes, after a 64-byte header | Consistent; mention the header in §1.0 |
