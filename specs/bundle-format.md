# Bundle format

- **Status**: draft (v0 is fixed by M0-40, after the partition encoding is decided by M0-35 and M0-36)
- **Owner**: STOR
- **Issue**: #10 (M0-12); finalized in #30 (M0-40)
- **Architecture sections**: §1.0 (the bundle), §1.1–§1.2 (topology, IDs), §1.4 (properties, attached files), §1.5 (catalog), §1.7 (data structures), §5 (WAL, checkpoint), §6.7 (dump, restore, rebuild)

## Scope

This spec defines a bundle's on-disk layout: its directory entries, the root `MANIFEST`, per-generation manifests, file naming, the generation-write protocol, reclamation of old generations (including Windows), checksums and fingerprints, the `LOCK` and its holder reporting, the supported filesystems, and the version rule.

It deliberately leaves open the byte encoding of topology partition files (directory, neighbors, edge IDs) and of the persisted `physical_of` hash table. M0-35 and M0-36 measure the options, and M0-40 fills them in and marks this spec v0. The WAL segment format belongs to M7 (1.0); this spec only reserves `wal/` and the manifest fields that point into it.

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

The encodings of `.dir`, `.nbr`, `.eid`, and `physical_of.idx` are open until M0-40 (open question 1). `stats.arrow` and `catalog.json` field lists are drafted with the M1 implementation and frozen at v0.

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

A lock conflict:

```text
>>> hopgraph.connect("graph.hop")
hopgraph.BundleLockedError: bundle_locked: graph.hop is open read-write in another process:
  PID 4127, python3 train.py, on this machine, since 2026-12-12 10:04:31.
Open it with hopgraph.connect("graph.hop", read_only=True), or start the explorer from that
session with db.ui().
```

## Open questions

1. **Partition and ID-index encodings** (STOR): `.dir`, `.nbr`, `.eid`, and `physical_of.idx` byte layouts, decided from M0-35 and M0-36 and fixed in M0-40.
2. **Pinned-generation growth** (STOR): a long-lived reader pins its generation while many writes go by; every pinned generation keeps its replaced files. Should the writer warn above a size threshold? Decide in M1 with the reclamation tests.
3. **Fingerprint strength** (STOR, ING): the 2 MiB sampled fingerprint plus `mtime` misses rare in-place edits. Offer `hopgraph refresh --full` to hash whole attached files? Decide in M2.
4. **Holder liveness on other hosts** (STOR): a holder record from another host (a bundle on a shared disk) can't be checked for liveness. Network filesystems are unsupported for writing, so this only affects removable disks moved between machines while open; decide whether to report the record's age.
5. **Catalog and statistics formats** (STOR, QRY): `catalog.json` and `stats.arrow` field lists are drafted in M1 and frozen at v0.

## Differences from architecture.md

To be resolved in architecture.md by M0-43:

| Architecture | This spec | Resolution |
| :--- | :--- | :--- |
| §1.0: `MANIFEST` holds the format version, current generation, and per-file checksums, and is replaced by temp file, `fsync`, rename | `MANIFEST` is a two-slot commit record updated in place; per-file checksums live in `gen-<N>/manifest.json` | Update §1.0's table and the atomic-switch wording |
| §1.0: unchanged files are "hard-linked or referenced"; `specs/` is "hard-linked" forward | Always referenced, never hard-linked (exFAT and FAT32 have no hard links) | Update §1.0 |
| §1.0 entries omit `tmp/` and `rejects/` | Both reserved, outside generations | Add to §1.0 (also listed in settings.md and ingest-spec.md) |
| §1.0 `LOCK`: "one read-write process, or any number of read-only processes" | One read-write process plus any number of read-only processes at the same time, each pinning its generation | Reword §1.0 and §5.1 |
| §1.0 reclamation: "once no open snapshot references it" | Per-file reclamation by the writer, with cross-process pins as shared locks on generation manifests | Add the mechanism to §1.0 |
| §1.0 integrity: "a checksum per file" | XXH3-128 per file; attached-file fingerprint defined as sampled XXH3-128 | Name the algorithm in §1.0 |
| §1.0 says nothing on filesystems | Network filesystems unsupported for writing; FAT32 file-size limit | Add a sentence to §1.0 |
