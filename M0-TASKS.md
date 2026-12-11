# M0 Task List: Foundations

Breaks [PLAN.md M0](PLAN.md#m0--foundations) into ordered, owned tasks. Every M0 deliverable, decision, and acceptance criterion maps to at least one task here (see [Coverage](#coverage)). The architecture is in [architecture.md](architecture.md) and the vocabulary in [CONCEPTS.md](CONCEPTS.md).

Sizes are estimates: **S** ≤ 2 days, **M** 3–5 days, **L** 1–2 weeks of one person's time. With the staffing below, M0 takes about 6 weeks; the critical path is datasets → CSR prototype → topology study → final bundle spec → acceptance.

## Tracking

Each task is a GitHub issue in the [M0 — Foundations milestone](https://github.com/jasonsgraham/hopgraph/milestone/1), labeled by `owner:` role, `wave:`, `size:`, and `kind:`. Dependencies are native "blocked by" links. All tasks are sub-issues of the tracking issue [#35](https://github.com/jasonsgraham/hopgraph/issues/35). Issue numbers differ from task IDs:

| Task | Issue | Task | Issue | Task | Issue |
| :--- | :--- | :--- | :--- | :--- | :--- |
| M0-01 | [#1](https://github.com/jasonsgraham/hopgraph/issues/1) | M0-15 | [#13](https://github.com/jasonsgraham/hopgraph/issues/13) | M0-32 | [#24](https://github.com/jasonsgraham/hopgraph/issues/24) |
| M0-02 | [#2](https://github.com/jasonsgraham/hopgraph/issues/2) | M0-16 | [#14](https://github.com/jasonsgraham/hopgraph/issues/14) | M0-33 | [#25](https://github.com/jasonsgraham/hopgraph/issues/25) |
| M0-03 | [#3](https://github.com/jasonsgraham/hopgraph/issues/3) | M0-17 | [#15](https://github.com/jasonsgraham/hopgraph/issues/15) | M0-34 | [#26](https://github.com/jasonsgraham/hopgraph/issues/26) |
| M0-04 | [#4](https://github.com/jasonsgraham/hopgraph/issues/4) | M0-18 | [#36](https://github.com/jasonsgraham/hopgraph/issues/36) | M0-35 | [#27](https://github.com/jasonsgraham/hopgraph/issues/27) |
| M0-05 | [#5](https://github.com/jasonsgraham/hopgraph/issues/5) | M0-20 | [#16](https://github.com/jasonsgraham/hopgraph/issues/16) | M0-36 | [#28](https://github.com/jasonsgraham/hopgraph/issues/28) |
| M0-06 | [#6](https://github.com/jasonsgraham/hopgraph/issues/6) | M0-21 | [#17](https://github.com/jasonsgraham/hopgraph/issues/17) | M0-37 | [#29](https://github.com/jasonsgraham/hopgraph/issues/29) |
| M0-07 | [#7](https://github.com/jasonsgraham/hopgraph/issues/7) | M0-22 | [#18](https://github.com/jasonsgraham/hopgraph/issues/18) | M0-40 | [#30](https://github.com/jasonsgraham/hopgraph/issues/30) |
| M0-10 | [#8](https://github.com/jasonsgraham/hopgraph/issues/8) | M0-23 | [#19](https://github.com/jasonsgraham/hopgraph/issues/19) | M0-41 | [#31](https://github.com/jasonsgraham/hopgraph/issues/31) |
| M0-11 | [#9](https://github.com/jasonsgraham/hopgraph/issues/9) | M0-24 | [#20](https://github.com/jasonsgraham/hopgraph/issues/20) | M0-42 | [#32](https://github.com/jasonsgraham/hopgraph/issues/32) |
| M0-12 | [#10](https://github.com/jasonsgraham/hopgraph/issues/10) | M0-25 | [#21](https://github.com/jasonsgraham/hopgraph/issues/21) | M0-43 | [#33](https://github.com/jasonsgraham/hopgraph/issues/33) |
| M0-13 | [#11](https://github.com/jasonsgraham/hopgraph/issues/11) | M0-30 | [#22](https://github.com/jasonsgraham/hopgraph/issues/22) | M0-44 | [#34](https://github.com/jasonsgraham/hopgraph/issues/34) |
| M0-14 | [#12](https://github.com/jasonsgraham/hopgraph/issues/12) | M0-31 | [#23](https://github.com/jasonsgraham/hopgraph/issues/23) | | |

## Owners

Owners are roles. Assign each role to a person in the last column before starting.

| Code | Role | Owns in M0 | Person |
| :--- | :--- | :--- | :--- |
| ARCH | Tech lead / architect | Repository conventions, extension ABI, license, decision sign-off, spec consistency, doc updates | |
| STOR | Storage engineer | Bundle format spec, CSR prototype, topology layout and I/O mode studies | |
| ING | Ingest engineer | Ingest spec schema, messy-input corpus, remote test servers | |
| QRY | Query / runtime engineer | Parser, scheduler, and factorized-representation spikes; Cypher oracle query set | |
| PERF | Benchmark engineer | Machines, datasets, harness, all external baselines, target recalibration | |
| INFRA | Build and release engineer | Workspace, CI, the performance-regression gate, HTTP stack and remote I/O client evaluations | |
| FE | Frontend engineer | Web skeleton, web API contract, renderer spike | |
| PY | Python / DX engineer | Settings model, Python skeleton, PyG baseline | |

**With four people**: (1) ARCH + QRY, (2) STOR, (3) ING + PY + FE, (4) PERF + INFRA. PERF carries the most work in weeks 2–5, so INFRA work should land in week 1.

## Conventions (set by M0-01)

```text
crates/hopgraph-*/   # the crates of architecture §10
python/hopgraph/     # Python package
web/                 # TypeScript explorer app
specs/               # M0 reference specifications
decisions/           # one decision record per M0 decision
bench/               # harness, scenarios, dataset scripts, results history
corpus/              # messy-input fixtures and expected-outcome files
spikes/              # throwaway prototypes; never a dependency of crates/
```

- **Decision record** (`decisions/NNNN-title.md`): context, options, measurements with the harness run that produced them, decision, and the doc changes it requires.
- **Spikes** answer an M0 question and are then frozen. Production code in M1+ is written fresh in `crates/`, reusing only what a decision record explicitly carries forward.
- **Baselines are never linked into HopGraph.** GPL-licensed baselines (e.g. Neo4j GDS Community Edition) run as separate processes from the harness.

## Order

```mermaid
flowchart LR
  W0[Wave 0: setup] --> W1[Wave 1: specs, harness, corpus, spikes]
  W1 --> W2[Wave 2: baselines and studies]
  W2 --> W3[Wave 3: decisions, recalibration, acceptance]
  M06[M0-06 machines] --> M07[M0-07 datasets]
  M07 --> M20[M0-20 CSR prototype]
  M20 --> M35[M0-35 topology study]
  M35 --> M40[M0-40 final bundle spec]
  M40 --> M43[M0-43 spec review]
  M07 --> M15[M0-15 harness]
  M15 --> M31[M0-31 algorithm baselines]
  M31 --> M35
  M31 --> M42[M0-42 recalibrate targets]
  M43 --> M44[M0-44 acceptance]
  M42 --> M44
```

Tasks within a wave run in parallel unless a dependency says otherwise.

### Wave 0 — Setup (week 1)

| ID | Task | Owner | Depends on | Size | Output / done when |
| :--- | :--- | :--- | :--- | :--- | :--- |
| M0-01 | Repository layout and conventions: the directories above, decision-record and spec templates, code-owner rules by role | ARCH, INFRA | — | S | Layout committed; templates in `decisions/` and `specs/` |
| M0-02 | Rust workspace: every crate of architecture §10 compiles (empty where not yet needed, including `hopgraph-txn` and `hopgraph-index`); pinned stable toolchain; format and lint config | INFRA | M0-01 | S | `cargo build` and lint pass locally |
| M0-03 | CI: build and test on Linux, macOS, Windows × x86-64, arm64; a Linux job under a 16 GB memory cap (cgroup); a scheduled benchmark job hook | INFRA | M0-02 | M | All jobs green on the empty workspace; the capped job fails a test that allocates 17 GB |
| M0-04 | Python and web skeletons: `python/hopgraph` builds a wheel around a stub shared library loaded with `ctypes`; `web/` builds an asset bundle; both run in CI | PY (python), FE (web) | M0-02 | S | Wheel installs and imports on every CI platform; web bundle builds |
| M0-05 | License decision | ARCH | — | S | Decision record; license file committed |
| M0-06 | Machines: a reference machine (16 GB, 8 cores, NVMe) and a secondary 64 GB, 8-core workstation; hardware and OS versions pinned and documented; benchmark hygiene (fixed CPU frequency policy, no background load) | PERF | — | M | `bench/machines.md` with exact specs; both machines reachable by the harness |
| M0-07 | Dataset acquisition: scripted download and checksums for soc-LiveJournal1, com-Orkut, Twitter-2010, com-Friendster, ogbn-arxiv, ogbn-products, ogbn-papers100M; one-time conversion of any non-text source to a text edge list; LDBC SNB SF1 loaded into Kùzu 0.11.3 and exported with `EXPORT DATABASE` | PERF | M0-06 | M | `bench/datasets/` scripts reproduce every file with matching checksums from a clean cache |

### Wave 1 — Specs, harness, corpus, spikes (weeks 1–3)

| ID | Task | Owner | Depends on | Size | Output / done when |
| :--- | :--- | :--- | :--- | :--- | :--- |
| M0-10 | Settings model (architecture §6.5): every setting, its default (marked provisional where M0 decides it), scopes, sources and their precedence (per-call > `db.set` > `connect` arguments > environment > default), and validation errors | PY | M0-01 | S | `specs/settings.md` |
| M0-11 | Ingest spec schema (architecture §2): every field including namespaces and spec-level options, defaults, the sniffer source of each field, serialization format, versioning, and one worked example per input class | ING | M0-10 | M | `specs/ingest-spec.md` |
| M0-12 | Bundle format spec v0, draft (architecture §1.0): directory entries, manifest fields, the generation-write protocol step by step, reclamation including Windows deferral, checksums, `LOCK` semantics and holder reporting, version rule. Partition file encoding left open until M0-35 | STOR | M0-01 | M | `specs/bundle-format.md` (draft) |
| M0-13 | Extension ABI design (architecture §6.6): registration points for readers, URL schemes, functions, procedures, and index types; ABI versioning; memory ownership across the C boundary; how built-ins register through it | ARCH | M0-02 | M | `specs/extension-abi.md` |
| M0-14 | Web API contract (architecture §7.1): endpoints, JSON payloads, Arrow IPC framing, progress events, cancellation, session token, write opt-in, element-budget enforcement, error shape; plus a mock server the frontend can build against in M1 | FE (ARCH reviews) | M0-10 | M | `specs/web-api.md`, machine-readable API description, and a runnable mock server |
| M0-15 | Benchmark harness core: scenario format, runner, wall time, peak RSS excluding clean file-backed pages (method documented per OS), hardware counters (cycles and instructions per byte or per edge, from Linux perf events and macOS kperf; wall time only where counters aren't available), cold- and warm-cache control, results history, and a report against [Performance Targets](PLAN.md#performance-targets) | PERF | M0-03, M0-06 | L | `bench/` runs a sample scenario on both machines, records counters on Linux and macOS, and appends to history |
| M0-16 | Messy-input corpus: every case listed in PLAN M0, each with an expected-outcome file (graph counts and adjacency, or the expected error message and location) | ING | M0-11 | L | `corpus/` with one expected-outcome file per fixture |
| M0-17 | Remote test servers: local HTTP and S3-compatible servers with credentials, runnable in CI | ING, INFRA | M0-03 | S | CI job serves the remote fixtures of M0-16 |
| M0-18 | CI performance-regression gate: on every pull request and nightly, a fixed set of kernel micro-benchmarks (starting with the M0 spike kernels and growing each milestone) runs on the reference machine as a self-hosted runner and is compared with `main` on instruction counts and wall time. A regression beyond a threshold set from measured noise fails the check, as simdjson's performance-check CI job does | INFRA, PERF | M0-03, M0-06, M0-15 | M | Gate runs on pull requests; a deliberately slowed kernel fails it and the unmodified one passes |
| M0-20 | **Spike: CSR prototype.** Build CSR files from a text edge list (in memory is acceptable for the spike; Twitter-2010 may be built on the 64 GB machine). Blocked delta + bit-packed encoding (128-entry blocks, SIMD decode) and a fixed-width variant; `degree` and `bfs` reordering; mmap and `pread` readers; PageRank, BFS, WCC, and triangle-count kernels | STOR | M0-02, M0-07 | L | `spikes/csr/` produces files for LiveJournal, Orkut, and Twitter-2010, and its kernels match NetworKit results on LiveJournal |
| M0-21 | **Spike: Cypher parser.** Both options parse the same subset (patterns including variable-length and Kùzu's `*SHORTEST`, `WHERE`, `RETURN`, `CALL`). Compare error messages on a fixed set of malformed queries, compile time, and code size | QRY | M0-02 | M | Comparison table, input to M0-41 |
| M0-22 | **Spike: morsel scheduler.** Custom work-stealing vs. an existing pool, on the M0-20 kernels: degree-aware splitting on Twitter-2010 supernodes, per-core utilization, and cancellation latency | QRY | M0-20 | M | Comparison table, input to M0-41 |
| M0-23 | **Spike: graph renderer.** sigma.js vs. cosmos (others optional) at 5,000 and 50,000 elements on a laptop integrated GPU: frame rate, layout time, bundle size, license | FE | M0-04 | M | Comparison table, input to M0-41 |
| M0-24 | HTTP stack evaluation: minimal embedded server vs. async framework; binary-size delta, dependency count, streaming and server-sent-event support | INFRA | M0-02 | S | Comparison table, input to M0-41 |
| M0-25 | Remote I/O client evaluation: object-store crate vs. per-provider SDKs; binary size, coverage of `http(s)`, S3, GCS, Azure, and Hugging Face, credential chains, and range requests tested against M0-17 | INFRA | M0-17 | S | Comparison table, input to M0-41 |

### Wave 2 — Baselines and studies (weeks 2–5)

| ID | Task | Owner | Depends on | Size | Output / done when |
| :--- | :--- | :--- | :--- | :--- | :--- |
| M0-30 | DuckDB and DuckPGQ baselines: scans, aggregations, filter + aggregate on a 100M-row Parquet file, join-based k-hop | PERF | M0-15, M0-07 | M | Results in harness history |
| M0-31 | NetworKit, GAPBS, and igraph baselines for every algorithm with a target, at 8 threads, on the reference machine and (for graphs that don't fit in 16 GB) the secondary machine. Out-of-memory failures are recorded as results | PERF | M0-15, M0-07 | L | Results in history, including whether Twitter-2010 loads in NetworKit on 16 GB |
| M0-32 | Neo4j GDS Community Edition baseline: import, projection, and run (PageRank, WCC, Louvain) timed end to end; 4-core cap recorded with each result | PERF | M0-15, M0-07 | M | Results in history |
| M0-33 | Kùzu 0.11.3 and LadybugDB baselines: ingest (`COPY`, schema declaration excluded), k-hop, cyclic patterns, `UNWIND` + `MERGE` write path; the Cypher oracle query set on LDBC SNB SF1 | PERF (QRY writes the query set) | M0-15, M0-07 | M | Results in history; oracle query set and expected results in `bench/oracles/` |
| M0-34 | PyG in-memory sampler baseline: `NeighborLoader` with fan-out [15, 10, 5] and batch size 1,024 on ogbn-products | PY | M0-15, M0-07 | S | Results in history |
| M0-35 | **Topology layout study** (architecture §4.5): decode overhead of compressed vs. fixed width, decoded cache on and off, and `reorder` none / degree / bfs, for PageRank, BFS, WCC, and triangle count on LiveJournal, Orkut, and Twitter-2010; bundle sizes; GAPBS and NetworKit as reference points | STOR, PERF | M0-20, M0-31 | L | Study report in `bench/studies/`; input to M0-41 for `topology_encoding`, decoded-cache policy, and `reorder` |
| M0-36 | **I/O mode study** (architecture §1.3): mmap vs. `pread` (plus async I/O where available) for random k-hop on Twitter-2010 on 16 GB, random feature-row fetch on ogbn-papers100M features, and sequential scans; on all three OSes | STOR | M0-20, M0-07 | M | Study report; input to M0-41 for `io_mode` and whether `auto` ships |
| M0-37 | **Spike: factorized representation** (architecture §3.7): group-tree layout and flattening rules; 2-hop aggregates through Twitter-2010 supernodes, factorized vs. flat | QRY | M0-20 | M | Layout and rules documented with measurements; input to M0-41 |

### Wave 3 — Decisions, recalibration, acceptance (weeks 5–6)

| ID | Task | Owner | Depends on | Size | Output / done when |
| :--- | :--- | :--- | :--- | :--- | :--- |
| M0-40 | Finalize bundle format spec v0: partition file layout and encoding fixed by the M0-35/M0-36 outcomes | STOR | M0-12, M0-35, M0-36 | S | `specs/bundle-format.md` marked v0 |
| M0-41 | Decision records for all ten M0 decisions (table below); ARCH signs off each | Per table | Per table | S each | Ten records in `decisions/`; provisional defaults in architecture §6.5 and §1.3 updated |
| M0-42 | Recalibrate [Performance Targets](PLAN.md#performance-targets) from the measured baselines and spike numbers; update PLAN.md, and DESIGN.md and architecture.md wherever a target or default changes | PERF, ARCH | M0-30 to M0-37 | M | Every target row cites the harness run it is based on |
| M0-43 | Spec consistency review: every `specs/` document against architecture.md, resolving each difference in one or the other | ARCH | M0-10, M0-11, M0-13, M0-14, M0-40, M0-41 | M | Review notes; zero open differences |
| M0-44 | M0 acceptance run: all PLAN M0 acceptance criteria checked on the reference machine (and the secondary machine where specified); CI green on every platform, including the performance-regression gate | PERF, ARCH | M0-03, M0-16, M0-18, M0-42, M0-43 | S | Acceptance report linked from PLAN.md M0 |

**Decision records (M0-41)**

| Decision | Evidence from | Owner |
| :--- | :--- | :--- |
| Cypher parser | M0-21 | QRY |
| Morsel scheduler | M0-22 | QRY |
| Factorized vector representation | M0-37 | QRY |
| HTTP stack | M0-24 | INFRA |
| Remote I/O client | M0-25 | INFRA |
| Graph renderer | M0-23 | FE |
| `io_mode` default | M0-36 | STOR |
| `topology_encoding` default and decoded-cache policy | M0-35 | STOR |
| `reorder` default | M0-35 | STOR |
| License | M0-05 | ARCH |

## Coverage

| PLAN M0 item | Tasks |
| :--- | :--- |
| Rust workspace and CI with a 16 GB capped job | M0-01, M0-02, M0-03, M0-04 |
| Bundle format spec v0 | M0-12, M0-40 |
| Ingest spec schema | M0-11 |
| Web API contract | M0-14 |
| Extension ABI design | M0-13 |
| Settings model | M0-10 |
| Benchmark harness | M0-15 |
| CI performance-regression gate | M0-18 |
| Dataset list | M0-07 |
| Baselines | M0-30 to M0-34 |
| Secondary machine | M0-06, M0-31 |
| Topology layout study | M0-20, M0-35 |
| I/O mode study | M0-20, M0-36 |
| Messy-input corpus | M0-16, M0-17 |
| Ten decisions | M0-41 (evidence: M0-05, M0-21 to M0-25, M0-35 to M0-37) |
| Acceptance: harness reproduces every baseline | M0-30 to M0-34, M0-42, M0-44 |
| Acceptance: an expected-outcome file per fixture | M0-16, M0-44 |
| Acceptance: specs reviewed and consistent with architecture.md | M0-43, M0-44 |

## Hand-offs to M1

Work that can start before M0 closes:

- **ING** starts M1 readers and the sniffer once M0-11 and M0-16 are done, testing against the corpus.
- **FE** builds the explorer against the M0-14 mock server (PLAN: the frontend starts in M1).
- **STOR** starts the production CSR builder once M0-40 is final.
- **QRY** starts the M3 parser groundwork once its M0-41 record is signed off.

## M0 Risks

| Risk | Mitigation |
| :--- | :--- |
| Twitter-2010 or another dataset has no stable plain-text source | M0-07 converts from the best pinned source once and checksums the result |
| Hundreds of GB of downloads and conversions delay Wave 2 | M0-06 and M0-07 start on day one; small datasets (LiveJournal, Orkut, ogbn-arxiv) unblock spikes first |
| macOS and Windows CI can't cap memory like a Linux cgroup | The capped job runs on Linux; macOS and Windows memory behavior is measured on the reference machine through the harness |
| The CSR prototype grows into production code | Spikes stay in `spikes/`; M1 reuses only what a decision record names |
| GDS Community Edition's import and projection dominate its timings | Phases are recorded separately as well as end to end, so the comparison is explicit |
