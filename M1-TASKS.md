# M1 Task List: Ingest and Topology

Breaks [PLAN.md M1](PLAN.md#m1--ingest-and-topology) into ordered, owned tasks. Every M1 deliverable and acceptance criterion maps to at least one task here (see [Coverage](#coverage)), as do the open M1 items of the M0 decision records. The architecture is in [architecture.md](architecture.md), the formats in [specs/](specs/), and the vocabulary in [CONCEPTS.md](CONCEPTS.md).

Sizes are estimates: **S** ≤ 2 days, **M** 3–5 days, **L** 1–2 weeks of one person's time. With the staffing below, M1 takes about 12 weeks. The critical path runs from core types to the binary files, the generation protocol, the CSR builder and the ingest pipeline, and then through the Twitter-2010 and com-Friendster targets to acceptance.

## Tracking

Each task is a GitHub issue in the [M1 — Ingest and Topology milestone](https://github.com/jasonsgraham/hopgraph/milestone/2), labeled by `owner:` role, `wave:`, `size:`, and `kind:`. Dependencies are native "blocked by" links. All tasks are sub-issues of the tracking issue [#101](https://github.com/jasonsgraham/hopgraph/issues/101). Issue numbers differ from task IDs:

| Task | Issue | Task | Issue | Task | Issue |
| :--- | :--- | :--- | :--- | :--- | :--- |
| M1-01 | [#70](https://github.com/jasonsgraham/hopgraph/issues/70) | M1-21 | [#81](https://github.com/jasonsgraham/hopgraph/issues/81) | M1-35 | [#92](https://github.com/jasonsgraham/hopgraph/issues/92) |
| M1-02 | [#71](https://github.com/jasonsgraham/hopgraph/issues/71) | M1-22 | [#82](https://github.com/jasonsgraham/hopgraph/issues/82) | M1-36 | [#93](https://github.com/jasonsgraham/hopgraph/issues/93) |
| M1-03 | [#72](https://github.com/jasonsgraham/hopgraph/issues/72) | M1-23 | [#83](https://github.com/jasonsgraham/hopgraph/issues/83) | M1-37 | [#94](https://github.com/jasonsgraham/hopgraph/issues/94) |
| M1-04 | [#73](https://github.com/jasonsgraham/hopgraph/issues/73) | M1-24 | [#84](https://github.com/jasonsgraham/hopgraph/issues/84) | M1-40 | [#95](https://github.com/jasonsgraham/hopgraph/issues/95) |
| M1-05 | [#74](https://github.com/jasonsgraham/hopgraph/issues/74) | M1-25 | [#85](https://github.com/jasonsgraham/hopgraph/issues/85) | M1-41 | [#96](https://github.com/jasonsgraham/hopgraph/issues/96) |
| M1-06 | [#75](https://github.com/jasonsgraham/hopgraph/issues/75) | M1-26 | [#86](https://github.com/jasonsgraham/hopgraph/issues/86) | M1-50 | [#97](https://github.com/jasonsgraham/hopgraph/issues/97) |
| M1-10 | [#76](https://github.com/jasonsgraham/hopgraph/issues/76) | M1-30 | [#87](https://github.com/jasonsgraham/hopgraph/issues/87) | M1-51 | [#98](https://github.com/jasonsgraham/hopgraph/issues/98) |
| M1-11 | [#77](https://github.com/jasonsgraham/hopgraph/issues/77) | M1-31 | [#88](https://github.com/jasonsgraham/hopgraph/issues/88) | M1-52 | [#99](https://github.com/jasonsgraham/hopgraph/issues/99) |
| M1-12 | [#78](https://github.com/jasonsgraham/hopgraph/issues/78) | M1-32 | [#89](https://github.com/jasonsgraham/hopgraph/issues/89) | M1-60 | [#100](https://github.com/jasonsgraham/hopgraph/issues/100) |
| M1-13 | [#79](https://github.com/jasonsgraham/hopgraph/issues/79) | M1-33 | [#90](https://github.com/jasonsgraham/hopgraph/issues/90) |  |  |
| M1-20 | [#80](https://github.com/jasonsgraham/hopgraph/issues/80) | M1-34 | [#91](https://github.com/jasonsgraham/hopgraph/issues/91) |  |  |

## Owners

The roles of [M0-TASKS.md](M0-TASKS.md#owners).

| Code | Owns in M1 |
| :--- | :--- |
| ARCH | Core types, errors, settings, extension registry, the work-stealing pool, doc sync, decision sign-off |
| STOR | VFS, binary files, ID index files, generations, CSR builder, reorder, append, temporary databases |
| ING | Ingest spec, readers, sniffer, fuzzing, ID resolution, pipeline, rejects, `rebuild` |
| QRY | The parser port named by decision 0002 (off the critical path) |
| PERF | Test oracles at scale, ingest benchmarks, targets, acceptance |
| INFRA | Test infrastructure, CI additions, the minimal C ABI, the CLI |
| PY, FE | Nothing on the M1 path. The Python package waits for M4. The frontend may start the explorer against the M0-14 mock server; that work is tracked under M6 |

## Conventions

- **Production code is written fresh in `crates/`.** Spikes are references and test oracles. Code moves from `spikes/` only where a decision record names it, and in M1 that is the parser of decision 0002 (M1-60).
- **Every file format follows its spec.** A difference found while implementing is resolved in the spec and in architecture.md in the same pull request (PLAN: docs move with the code).
- **Every reader is a built-in registered through the extension registry** (specs/extension-abi.md, Built-ins). Nothing in the ingest pipeline names a concrete reader.
- **Every task's tests run in CI on all six platforms** unless the task says otherwise. Data-scale checks (Twitter-2010, com-Friendster) run through the harness on ref-mac.
- **Errors use the codes and messages of the specs.** An error a spec doesn't list is added to the spec first.

## Order

```mermaid
flowchart LR
  W0[Wave 0: core, VFS, pool, test infrastructure] --> W1[Wave 1: storage format, readers, sniffer]
  W1 --> W2[Wave 2: ID resolution, CSR build, pipeline]
  W2 --> W3[Wave 3: C ABI and CLI]
  W3 --> W4[Wave 4: benchmarks, docs, acceptance]
  M101[M1-01 core types] --> M110[M1-10 binary files]
  M103[M1-03 VFS] --> M110
  M110 --> M112[M1-12 generations]
  M112 --> M131[M1-31 CSR builder]
  M130[M1-30 ID resolution] --> M131
  M120[M1-20 delimited reader] --> M134[M1-34 ingest pipeline]
  M131 --> M134
  M134 --> M140[M1-40 C ABI]
  M140 --> M141[M1-41 CLI]
  M141 --> M150[M1-50 ingest benchmarks]
  M150 --> M152[M1-52 acceptance]
```

Tasks within a wave run in parallel unless a dependency says otherwise.

### Wave 0 — Core, VFS, pool, test infrastructure (weeks 1–2)

| ID | Task | Owner | Depends on | Size | Output / done when |
| :--- | :--- | :--- | :--- | :--- | :--- |
| M1-01 | Core types in `hopgraph-core`: node and edge ID width generics (u32/u64) with one code path per width; the error type, carrying the codes and messages of every spec; the settings registry for the seven M1 settings of specs/settings.md (values, sources and precedence, validation, listing, `HOPGRAPH_` variables, near-miss hints); a progress sink and a cancellation token. Adds `cargo-deny` with the first third-party dependency (decision 0001) | ARCH | — | M | The settings examples in specs/settings.md pass as tests; `cargo deny check` runs in CI |
| M1-02 | Extension registry for built-ins: the reader and URL-scheme registration points of specs/extension-abi.md and its Rust ergonomics. Loading from disk stays post-1.0 | ARCH | M1-01 | M | A test reader registered through it is found by container and by extension; `hopgraph.extensions` lists built-ins |
| M1-03 | VFS in `hopgraph-storage`: mmap with the required access hints (random, sequential, will-need) and positioned-read scans for files larger than free memory, on macOS, Linux, and Windows (decision 0008); an in-memory backend; padded reads of the last partial block | STOR | M1-01 | M | Tests per platform in CI; a file opened read-only is never written |
| M1-04 | SIMD tiers: runtime CPU detection, the tiers of `simd_tier` (scalar, NEON, AVX2, AVX-512), a forced tier for tests, and a test macro that runs a test under every tier the runner supports | STOR | M1-01 | S | `setting_not_available` for a tier above the CPU's; tier tests run on all six CI platforms |
| M1-05 | Work-stealing pool (decision 0003): one pool sized by `threads`, per-job deques, priorities, weight-bounded morsels with splitting as work is taken, cancellation checked before every morsel. It lives where ingest can reach it (see M1-05 note). Ports the spike's coverage and stress tests | ARCH | M1-01 | M | Spike tests pass; a cancelled job stops within one morsel; the loom model check of decision 0003 stays a pre-M3 item |
| M1-06 | Test infrastructure: a Rust corpus runner that ingests each fixture and compares it with its `expected.json` (counts, adjacency through logical IDs, directedness, namespaces, error code and location); a neighbor-list oracle comparing a bundle with its input edge multiset; a crash-injection harness that kills a child process at random points; all wired into `cargo test` and CI | INFRA, ING | M1-01 | M | The runner reports every fixture as pending; the oracle and crash harness have self-tests |

**M1-05 note.** Decision 0003 makes the pool serve ingest too, but crates/README.md places the scheduler in `hopgraph-runtime`, which `hopgraph-ingest` may not depend on. The pool moves to `hopgraph-core`, and `hopgraph-runtime` keeps the push pipeline and operators that use it. crates/README.md, architecture §10, and `.github/scripts/check-layering` change with the task.

### Wave 1 — Storage format, readers, sniffer (weeks 2–6)

| ID | Task | Owner | Depends on | Size | Output / done when |
| :--- | :--- | :--- | :--- | :--- | :--- |
| M1-10 | Topology files (specs/bundle-format.md, Binary files): the 64-byte header; `.dir` dense and sparse; `.nbr` `fixed` and `compressed` with SIMD block decode and the per-partition fixed fallback; `.eid`; writers and mmap readers; check-edge by binary search; XXH3-128 per file | STOR | M1-01, M1-03, M1-04 | L | Round-trip tests for both encodings and both widths under every SIMD tier; the spec's worked example reproduces byte for byte |
| M1-11 | ID index files: `logical_of` as an Arrow column, the `physical_of.idx` hash table (linear probing over tag and physical ID, confirmed through `logical_of`), and the absent bitset of the dense-integer path; per namespace | STOR | M1-01, M1-03 | M | Lookups of every key, and misses, in tables at several load factors; the file opens without being read into memory |
| M1-12 | Generations (specs/bundle-format.md): root `MANIFEST` slots, `gen-N/manifest.json`, the generation-write protocol, open (slots and manifest only), pins, per-file reclamation with deferred deletion on Windows, `LOCK` with the holder's PID, program, host, and start time, `tmp/` and `rejects/`, network-filesystem refusal for writes | STOR | M1-10, M1-11 | L | 20 commits with no readers leave one generation, and a pinned generation survives until its reader closes, on all three OSes; a locked open names the holder; a torn slot is detected |
| M1-13 | `verify`: every file's checksum and size against the manifest, plus structural checks (offsets monotonic, neighbors in range, edge IDs in range, index tags consistent) | STOR | M1-12 | S | A flipped byte in any file is reported with the file name |
| M1-20 | Delimited-text reader (architecture §2.5): SIMD structural indexing; exact parallel chunking by quote parity, with speculative parsing for commented files whose comments contain quotes; whitespace-run delimiters, comments, null tokens, BOM; SWAR integers, Eisel–Lemire floats, UTF-8 validation in the same pass; padded tail; output as Arrow batches through the registry | ING | M1-02, M1-03, M1-04, M1-05 | L | Every delimited corpus fixture parses identically with 1 and 8 threads and under every forced tier, including quoted newlines and backslash-escaped quotes |
| M1-21 | Compression and multiple files: gzip by one feeding thread; multi-member (BGZF) gzip and multi-frame zstd in parallel; magic-byte detection; globs and directories in sorted path order | ING | M1-20 | M | The `compression/` and `files/` fixtures parse; BGZF and multi-frame inputs use every thread |
| M1-22 | JSON Lines reader and decision record 0011: an existing Rust SIMD JSON parser vs. HopGraph's own structural indexer, compared on throughput, on-demand field extraction, and binary size; the chosen one implemented with nested field paths | ING | M1-02, M1-05 | M | Decision record signed off by ARCH; the `jsonl/` fixtures parse |
| M1-23 | Columnar and array readers for topology input: Parquet, Arrow IPC, `.npy`, and `.npz` (`edge_index`, 2×E or E×2) as `edges` and node-ID sources. Attaching their properties is M2 | ING | M1-02, M1-03 | M | The `columnar/` and `arrays/` fixtures ingest their topology |
| M1-24 | Ingest spec: parse, validate against specs/ingest-spec.schema.json, resolve paths and defaults, serialize the resolved spec; the errors of specs/ingest-spec.md | ING | M1-01 | M | Every `spec/` fixture and every worked example in specs/ingest-spec.md round-trips |
| M1-25 | Sniffer (architecture §2.3): container and compression, dialect scoring, header, column types, roles and mapping, confidence flags, `sniff_strict` errors that name the override; tuned against the corpus | ING | M1-20, M1-24 | L | Every fixture's `sniff` assertions pass, and low-confidence fixtures fail with their expected message |
| M1-26 | Continuous fuzzing: `cargo-fuzz` targets for the sniffer and every reader, seeded from the corpus, run by a nightly CI job that keeps its corpus between runs and opens an issue on a crash | ING, INFRA | M1-20, M1-25 | M | Nightly job green; a planted panic is found and reported |

### Wave 2 — ID resolution, CSR build, pipeline (weeks 5–10)

| ID | Task | Owner | Depends on | Size | Output / done when |
| :--- | :--- | :--- | :--- | :--- | :--- |
| M1-30 | ID resolution (architecture §1.2, §2.5): namespaces; dense-integer fast path detection with the absent bitset; the out-of-core dictionary (hash table within budget, hash-partitioned spill beyond it); deterministic order of implicit nodes; node IDs from `nodes` files; `on_missing_endpoint`; the streaming endpoint rewrite | ING, STOR | M1-05, M1-11, M1-33 | L | Same IDs with 1 and 8 threads; the colliding-namespace and missing-endpoint fixtures pass; a dictionary larger than `memory_limit` spills and completes |
| M1-31 | Out-of-core bucketed CSR builder: radix buckets sized from `memory_limit`; per-bucket sort and encode; `out`/`in` and symmetric `both` partitions; global edge-ID ranges and when edge IDs are stored (architecture §1.1); sparse directories for rare types; ID width chosen at first ingest; `directed`, `duplicates`, self-loops; reciprocity and self-loop counts | STOR | M1-10, M1-12, M1-30, M1-33 | L | The neighbor-list oracle passes for every layout, both widths, and both encodings; peak memory stays within `memory_limit` on an input larger than it |
| M1-32 | `reorder` `degree` and `bfs` (decision 0010): permutation from parse-time degrees or a first CSR pass, applied in the endpoint rewrite, persisted through `logical_of`; refused when an attached node file pins positions | STOR | M1-31 | M | The oracle passes for every `reorder` option |
| M1-33 | Memory accounting and spill: an allocator budget against `memory_limit` used by every ingest buffer; `temp_directory` rules (the bundle's `tmp/` for read-write opens, the OS temp dir otherwise); `memory_limit_exceeded` naming the operation and the setting | STOR | M1-01, M1-12 | M | Ingest under a 64 MiB limit completes or fails with that error, never by running out of memory; spill files are removed on success, failure, and cancellation |
| M1-34 | Ingest pipeline: parse → resolve → bucket → encode → catalog and statistics (counts per label and type, degree distribution) → commit; `on_error` and rejects (architecture §2.6); the ingest report; progress by bytes, rows, and phase; cancellation leaving the previous generation current | ING | M1-20, M1-24, M1-31 | L | Every corpus fixture except `remote/` and `kuzu/` (M2) meets its expected outcome; crash injection at random points always leaves a bundle that opens to the previous generation and passes `verify` |
| M1-35 | Append ingest (architecture §2.5): new node ranges, new types as new partitions, new edge-ID ranges for existing types, the one-pass merge, explicit edge IDs from then on; only touched types rewritten | STOR | M1-34 | M | Appending a second file matches a from-scratch ingest of both through the oracle; untouched partitions are referenced, not rewritten |
| M1-36 | Temporary databases and `save` (architecture §2.8): a bundle in `temp_directory` deleted on close, and `save` moving its generation into a named bundle without re-ingesting | STOR | M1-34 | S | `save` produces a bundle that passes `verify`; a temporary database leaves nothing behind after close or a crash on next start |
| M1-37 | `rebuild` (architecture §6.7): re-run the stored specs against their inputs, verified by fingerprint, reporting what it drops | ING | M1-34, M1-35 | S | A rebuilt bundle is identical in content to the original, including after an append |

### Wave 3 — C ABI and CLI (weeks 8–10)

| ID | Task | Owner | Depends on | Size | Output / done when |
| :--- | :--- | :--- | :--- | :--- | :--- |
| M1-40 | Minimal C ABI in `hopgraph-capi`: open and close, settings, sniff, ingest with progress callbacks and cancellation, stats, verify, rebuild. The first slice of M4's ABI; every surface reaches the engine through it (architecture invariant 4) | INFRA | M1-34 | M | A C test program ingests, stats, and verifies a fixture on every CI platform |
| M1-41 | CLI: `hopgraph sniff`, `ingest` (with `--undirected`), `stats` (counts, degree distribution, reciprocity), `verify`, `rebuild`; progress output by the `progress` setting; error output with codes | INFRA | M1-40 | M | CLI tests on every platform; `hopgraph ingest` on soc-LiveJournal1 prints the ingest report |

### Wave 4 — Benchmarks, docs, acceptance (weeks 10–12)

| ID | Task | Owner | Depends on | Size | Output / done when |
| :--- | :--- | :--- | :--- | :--- | :--- |
| M1-50 | Ingest benchmarks: harness scenarios for HopGraph ingest of soc-LiveJournal1, Twitter-2010, and com-Friendster (undirected), bundle size, and cold reopen, with `checks` in bench/targets.toml for each matching target row; recorded on ref-mac | PERF | M1-41 | M | Recorded runs; `bench/report` shows each M1 target met or missed |
| M1-51 | Doc sync and decisions: architecture.md and every spec match what was built; decision 0011 (JSON parser) and the rustls crypto provider (decision 0006: aws-lc or ring) recorded and signed off | ARCH | M1-34, M1-22 | S | No open difference between specs/ and architecture.md; decisions index updated |
| M1-52 | M1 acceptance run: every PLAN M1 acceptance criterion checked, on the reference machine for the data-scale ones and on all three OSes for reclamation | PERF, ARCH | M1-13, M1-26, M1-32, M1-35, M1-36, M1-37, M1-50, M1-51 | S | Acceptance report in bench/acceptance/M1.md, linked from PLAN.md M1 |

### Off the critical path

| ID | Task | Owner | Depends on | Size | Output / done when |
| :--- | :--- | :--- | :--- | :--- | :--- |
| M1-60 | Parser port (decision 0002): the spike's lexer and expression parser into `hopgraph-query`; the parse-tree corpus, the openCypher TCK parse cases, and the fuzz target (no panics; print and re-parse gives the same tree) in CI | QRY | M1-01 | M | Corpus and TCK parse cases pass in CI; fuzz target runs nightly with M1-26's job |

## Carried over from M0

These stay open on [#6](https://github.com/jasonsgraham/hopgraph/issues/6) (hardware) and don't block M1:

- [#36](https://github.com/jasonsgraham/hopgraph/issues/36): the CI performance-regression gate. Once it runs, M1-10's decode kernels and M1-20's parser join its kernel set.
- [#28](https://github.com/jasonsgraham/hopgraph/issues/28): the Windows half of the I/O study. M1-03's Windows hints are written from decision 0008 and checked when it runs.
- The 64 GB NetworKit baselines of [#6](https://github.com/jasonsgraham/hopgraph/issues/6).

## Coverage

| PLAN M1 item | Tasks |
| :--- | :--- |
| Readers (delimited text, JSON Lines, Parquet, Arrow IPC, `.npy`/`.npz`; gzip/zstd; globs and directories), registered through the extension ABI | M1-02, M1-20, M1-21, M1-22, M1-23 |
| Continuous fuzzing of the sniffer and every reader | M1-26 |
| Sniffer, confidence flags, `sniff_strict`, `hopgraph sniff` | M1-25, M1-41 |
| Roles `edges`, `adjacency`, `mixed`, node IDs from `nodes` files | M1-20, M1-23, M1-30, M1-34 |
| ID resolution: namespaces, dense-integer path, out-of-core dictionary, persisted index | M1-11, M1-30 |
| Out-of-core bucketed CSR builder | M1-10, M1-31 |
| Directedness per type, `duplicates`, `on_missing_endpoint`, reciprocity and self-loops | M1-30, M1-31 |
| Bundle writer and reader, generations, `LOCK`, checksums, `hopgraph verify` | M1-12, M1-13, M1-41 |
| Generation reclamation including deferred deletion on Windows | M1-12 |
| Append ingest | M1-35 |
| Temporary databases and `save` | M1-36 |
| `hopgraph rebuild` | M1-37, M1-41 |
| Settings `memory_limit`, `threads`, `temp_directory`, `io_mode`, `progress`, `sniff_strict`; spill directory rules | M1-01, M1-33 |
| VFS with both I/O paths | M1-03 |
| `reorder` and `topology_encoding` | M1-10, M1-32 |
| Errors, rejects, progress, cancellation | M1-01, M1-34 |
| `hopgraph ingest`, `hopgraph stats` | M1-40, M1-41 |
| Acceptance: every fixture to its expected graph or error | M1-06, M1-34 (`remote/` and `kuzu/` fixtures in M2) |
| Acceptance: identical output with 1 and 8 threads and every `simd_tier` | M1-04, M1-20 |
| Acceptance: Twitter-2010 and com-Friendster targets | M1-50 |
| Acceptance: append ingest matches a from-scratch ingest | M1-35 |
| Acceptance: killed ingest leaves the previous generation | M1-06, M1-34 |
| Acceptance: reclamation after 20 generations, pinned generations survive, all three OSes | M1-12 |
| Acceptance: neighbor lists equal the input for every layout, width, encoding, and `reorder` | M1-06, M1-31, M1-32 |
| Acceptance: `rebuild` reproduces the bundle | M1-37 |
| Acceptance: a locked bundle names its holder | M1-12 |
| Decision 0001: license check with the first dependency | M1-01 |
| Decision 0002: parser port with corpus, TCK, and fuzzing | M1-60 |
| Decision 0003: one pool for queries, algorithms, and ingest | M1-05 |
| Decision 0006: rustls crypto provider | M1-51 |

## Hand-offs to M2 and M4

- **ING** starts M2's attached columns once M1-23's readers and M1-12's attached-file registry exist.
- **INFRA and PY** grow M1-40's C ABI into M4's, and the Python package starts on it.
- **QRY** continues from M1-60 into M3's binder and planner.

## M1 Risks

| Risk | Mitigation |
| :--- | :--- |
| Twitter-2010 or com-Friendster ingest exceeds 12 GiB peak RSS | M1-33's budget covers every buffer; M1-31 sizes buckets from it; M1-50 runs early on a partial pipeline to find the large allocations |
| Exact parallel chunking is wrong on rare dialects | Corpus fixtures with quoted newlines and escaped quotes, the 1- and 8-thread identity check, and M1-26's fuzzing |
| Crash safety differs between filesystems and OSes | M1-06's crash harness runs on all three OSes in CI; the protocol has one commit point (the slot write) |
| Windows can't delete a mapped file | Deferred deletion in M1-12, tested on Windows runners |
| The pool's placement conflicts with the crate layering | M1-05 moves it to `hopgraph-core` and updates the layering check in the same task |
