# Specifications

Reference specifications written in M0. Each one is normative for implementation and must stay consistent with [architecture.md](../architecture.md); M0-43 ([#33](https://github.com/jasonsgraham/hopgraph/issues/33)) reviews all of them. Start a new spec from [_template.md](_template.md).

| Spec | Task | Owner | Status |
| :--- | :--- | :--- | :--- |
| [`settings.md`](settings.md) | M0-10 [#8](https://github.com/jasonsgraham/hopgraph/issues/8) | PY | draft |
| [`ingest-spec.md`](ingest-spec.md), with [`ingest-spec.schema.json`](ingest-spec.schema.json) | M0-11 [#9](https://github.com/jasonsgraham/hopgraph/issues/9) | ING | draft |
| [`bundle-format.md`](bundle-format.md) | M0-12 [#10](https://github.com/jasonsgraham/hopgraph/issues/10), finalized in M0-40 [#30](https://github.com/jasonsgraham/hopgraph/issues/30) | STOR | v0 |
| [`extension-abi.md`](extension-abi.md), with [`extension-abi.h`](extension-abi.h) | M0-13 [#11](https://github.com/jasonsgraham/hopgraph/issues/11) | ARCH | draft |
| [`web-api.md`](web-api.md), with [`web-api.openapi.yaml`](web-api.openapi.yaml) and the mock server in [`web/mock/`](../web/mock/) | M0-14 [#12](https://github.com/jasonsgraham/hopgraph/issues/12) | FE | draft |
| [`python-runtime.md`](python-runtime.md), enforced by [`.github/scripts/check-python`](../.github/scripts/check-python) | [#44](https://github.com/jasonsgraham/hopgraph/issues/44) | PY | v0 |

## Error codes

Every error and warning has one stable snake_case code across all surfaces (Python, the C ABI, the CLI, and the web API). Each spec lists its codes in a table headed `Code` (or `Warning code`); `hopgraph-core`'s `ErrorCode` and `WarningCode` hold exactly the codes of those tables, and a test fails when they differ. Messages follow *what is wrong; why; how to fix it*. Codes no single spec owns:

| Code | When |
| :--- | :--- |
| `cancelled` | The caller cancelled the operation (a C ABI or Python call, a web API job, or an extension callback). Work already committed stays; a generation write that hadn't committed leaves the previous generation current |
| `io_error` | The operating system failed a read, write, or create (permission denied, disk full, a device error). The message names the file and the OS error |

## Consistency review (M0-43)

[#33](https://github.com/jasonsgraham/hopgraph/issues/33), 2026-12-22, ARCH. Every spec above was read against architecture.md after decisions 0002–0010 ([decisions/](../decisions/README.md)) were applied. **Open differences: none.**

**Listed differences.** Each spec's "Differences from architecture.md" table is resolved in architecture.md and kept as the record:

| Spec | Rows | Architecture sections changed |
| :--- | ---: | :--- |
| [`bundle-format.md`](bundle-format.md) | 12 | §1.0 (two-slot `MANIFEST`, `gen-N/manifest.json`, references instead of hard links, `tmp/` and `rejects/`, pins and per-file reclamation, XXH3-128, filesystems, 64-byte headers), §1.1 (both encodings, list-relative first gap, four lanes, plain `.eid`), §1.2 (`physical_of` structure), §1.7A, §3.1, §5.1 |
| [`ingest-spec.md`](ingest-spec.md) | 9 | §1.2 (namespace options, implicit-node order), §1.4F (integer widening), §2.1 (per-type `directed` and `duplicates`, `edge_id`, feature keys, all options), §2.3, §2.6 (`rejects_directory`), §6.3 (`SniffResult`) |
| [`settings.md`](settings.md) | 9 | §1.3, §3.1, §3.3C (tier per session), §6.3 (module-level `set`/`reset`/`settings`, `read_graph(settings=…)`), §6.5 (precedence, reset, `progress`, available CPUs and memory, session temp directories) |
| [`extension-abi.md`](extension-abi.md) | 5 | §3.1 (`hopgraph.extensions`, namespaced items), §6.6 (host services, load once, `.hopext` and Ed25519, `allow_unsigned_extensions`, naming) |
| [`web-api.md`](web-api.md) | 5 | §7.1 (fragment token, `Authorization: Bearer`, Host and Origin checks, SSE through `fetch`, element-stream schema, Arrow extension types), §7.2 (budget protocol, directory listing for the ingest screen) |
| [`python-runtime.md`](python-runtime.md) | 2 | §6.3 (free-threaded builds, lazy native load, no optional imports) |

**Found in the review** and fixed in the spec:

- `bundle-format.md` still called the default `topology_encoding` undecided; it now states `fixed` (decision 0009).
- `settings.md`: `ui_element_budget`'s provisional upper bound is now 200,000, the largest size the renderer spike measured (decision 0007), here, in `web-api.openapi.yaml`, and in the mock server; the scheduler reference names decision 0003; the remote I/O settings question now points at M2 and decision 0006.

**Checked and consistent**: architecture §1.3's `io_mode` and §4.5's `decoded_cache` against settings.md and decisions 0008 and 0009 (aligned in M0-41); the ingest-spec schema's `reorder` and `topology_encoding` enums and defaults; the web API's limits against §7.2.
