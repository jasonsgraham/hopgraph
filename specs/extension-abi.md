# Extension ABI

- **Status**: draft
- **Owner**: ARCH
- **Issue**: #11 (M0-13)
- **Architecture sections**: §6.6 (extensions), §6.1 (C ABI), §2.2 (containers and remote readers), §3.1 (functions and procedures), §3.3 (morsels, cancellation), §1.3 (memory limit), §1.6 (indexes), §10 (`hopgraph-core` extension registry)
- **Header**: [extension-abi.h](extension-abi.h) (C11 and C++17; normative together with this text)

## Scope

This spec defines the binary interface between HopGraph and its extensions: the entry point and handshake, compatibility rules, the host services an extension may call, and the six registration points (readers, URL schemes, scalar functions, aggregate functions, procedures, index types). It also defines how built-in features use the same interface from M1, and the install, signing, and load policy.

Timeline (architecture §6.6, PLAN T7): the interface is designed in M0; built-in readers, filesystems, functions, and procedures register through it from M1 onward; loading extensions from disk, installing them, and signing ship after 1.0. Index types are provisional until M7.

Out of scope: graph-kernel access for extensions (Pregel-style vertex programs, direct CSR reads), which is post-1.0 (architecture §4.6); the safe Rust wrapper crate, sketched under [Rust ergonomics](#rust-ergonomics) but built later.

## Specification

### Model

- An **extension** is a dynamic library (`.so`, `.dylib`, `.dll`) that exports one C symbol, `hopgraph_extension_init_v1`, with the type `hopgraph_extension_init_v1_fn`.
- An extension is loaded at most once per process, and never unloaded: registered items live until the process exits. (Unloading would require proving that no session, plan cache entry, or Arrow buffer still points into the library.)
- Extensions register **items**. Every item an extension registers is named `<extension>.<local name>`: functions are called as `spatial.distance(a, b)`, procedures as `CALL spatial.nearest(...)`, readers by their `format` value, filesystems by their URL scheme.
- Everything crosses the boundary as C types and the Arrow C Data and C Stream Interfaces. No Rust, C++, or allocator-specific types cross it.

### Loading

1. The host opens the library and looks up `hopgraph_extension_init_v1`. A missing symbol fails with `extension_invalid`.
2. The host calls it with its `hopgraph_ext_host` table and a registrar. The extension fills `hopgraph_ext_info`, checks `host->abi_version` and `host->struct_size`, and registers its items through the `register_*` functions.
3. The host checks the result:
   - `info.abi_version` must equal the host's major ABI version (`HOPGRAPH_EXT_ABI_VERSION`), and `info.min_hopgraph_version` must not be newer than the host. Otherwise loading fails with `extension_incompatible`, naming both versions.
   - `info.name` must match `[a-z][a-z0-9_]{0,31}`, must not be `hopgraph`, `db`, or the name of a loaded extension, and must equal the name the user asked to load. Otherwise `extension_invalid` or `extension_conflict`.
   - Every registration must have succeeded. If the init function returns `HOPGRAPH_ERROR` or any registration failed, nothing it registered becomes visible, and loading fails with the extension's error.
4. Registered items become visible to sessions that start operations after loading completes.

`init` runs once, on one thread, with no session context. It must not start threads that outlive it, and its `info` strings must stay valid for the life of the process (static storage).

### Compatibility

- `HOPGRAPH_EXT_ABI_VERSION` is a major version. An incompatible change (removing or reordering a field, changing a signature or semantics) increments it and renames the entry symbol (`hopgraph_extension_init_v2`), so a host can support several majors at once.
- Within a major, every struct starts with `uint32_t struct_size`, set by whichever side fills it in, and fields are only appended. A reader of a struct ignores bytes beyond the fields it knows, and treats fields beyond the other side's `struct_size` as absent (NULL or 0). A host table field that an older host doesn't have is therefore absent, and extensions check `host->struct_size` before using functions added later.
- Flags are append-only bitmasks; unknown flags set by an extension make the registration fail with `extension_invalid`, so an extension never silently loses semantics it asked for.

### Contexts

Every callback except `init` and the `destroy_*`/`close` functions receives a `hopgraph_ext_context *`. It identifies the session and operation the call belongs to, and it is the handle for host services: errors, warnings, memory, temp files, cancellation, progress, settings, and queries. A context is valid only during the call it is passed to; extensions must not store it.

### Threading

- `bind` callbacks run on the planning thread. `execute`, `update`, `combine`, `finalize`, `scan`, `take`, filesystem reads, and index lookups run on morsel worker threads (architecture §3.3), often several at once.
- A bind state is shared by every worker of the operation: it is read-only after `bind` returns, and callbacks receiving it must be safe to call concurrently. Per-call scratch memory comes from `host->alloc` or the stack.
- Reader and filesystem states (`state`, `handle`) are used by one thread at a time; the host serializes calls on the same state. Different splits of one file are scanned through different `scan` calls, possibly concurrently, and the `ArrowArrayStream` each returns is consumed by one thread.
- Callbacks must not block indefinitely and must not call back into the host from threads they create.

### Errors

- A callback that fails calls `host->set_error(ctx, code, message, details_json)` and returns `HOPGRAPH_ERROR`. Codes are stable snake_case strings and messages follow the shared contract: *what is wrong; why; how to fix it*. `details_json` is a JSON object or NULL.
- Extensions should reuse engine codes where they fit (`parse_error`, `column_not_found`, `memory_limit_exceeded`, `cancelled`), and otherwise prefix their own with the extension name (`spatial_invalid_geometry`).
- The host reports the error with the extension and item named: `spatial.distance: spatial_invalid_geometry: …`. An engine code keeps its code; an extension's own code is reported as `extension_error`, with the extension's code in `details.code`. Warnings follow the same rule with `extension_warning`.
- If a callback calls `set_error` more than once, the first error is reported: it is the cause, and later calls usually re-report it on the way out.
- A callback that returns `HOPGRAPH_ERROR` without calling `set_error` is reported as `extension_error` with a generic message, and the extension is flagged in `CALL hopgraph.extensions()`.
- Panics and C++ exceptions must never unwind across the boundary. An extension catches them at every entry point and converts them to errors; the Rust wrapper does this automatically. Unwinding into the host is undefined behavior.
- `ArrowArrayStream.get_next` returning nonzero must leave a message in `get_last_error`; the host reports it as the extension's error. A message of the form `<code>: <message>` (`parse_error: line 12: …`) is reported with that code, as `set_error` would.

### Memory

- Engine memory is charged to the session's `memory_limit` (architecture §1.3; [settings.md](settings.md#memory_limit)). Extensions allocate through `host->alloc` and `host->free`, which charge and credit the session. When the limit is reached, `alloc` returns NULL after setting `memory_limit_exceeded` on the context; the callback must return `HOPGRAPH_ERROR`.
- Memory an extension can't route through `alloc` (inside a third-party library) is declared with `host->reserve` before use and `host->release` after.
- Arrow arrays an extension returns own their buffers through their `release` callbacks, as the Arrow C Data Interface specifies. Buffers allocated with `host->alloc` stay charged until released. Arrays the host passes in are borrowed for the duration of the call; an extension that needs them longer copies them, or for streams, the host keeps them alive until the stream is released.
- Operators that can exceed the limit spill: extensions create spill files with `host->create_temp_file` (in the session's `temp_directory`, deleted on close) and write them with `host->file_write`. Aggregates spill through `serialize`/`deserialize` or trivially copyable states ([Aggregate functions](#aggregate-functions)).

### Cancellation and progress

Long-running callbacks poll `host->is_cancelled(ctx)` at least every 10 ms of work, and on cancellation return `HOPGRAPH_ERROR` with code `cancelled`. Callbacks that know their total work report it with `host->report_progress(ctx, done, total)`; the host merges reports into the operation's progress (architecture §3.3D). A stream's `get_next` has no context, so the host checks cancellation between batches; readers keep each batch well under 10 ms of work.

### Host API

The `hopgraph_ext_host` table:

| Group | Functions | Contract |
| :--- | :--- | :--- |
| Identity | `abi_version`, `hopgraph_version`, `platform` | Platform strings: `linux-x86_64`, `linux-arm64`, `macos-x86_64`, `macos-arm64`, `windows-x86_64`, `windows-arm64` |
| Registration | `register_scalar_function`, `register_aggregate_function`, `register_procedure`, `register_reader`, `register_filesystem`, `register_index_type` | Only during `init`. The host copies the descriptor; the strings and `user_data` it points to must outlive the process |
| Errors | `set_error`, `warn` | As above; warnings surface like engine warnings ([settings.md](settings.md#validation)) |
| Memory | `alloc`, `free`, `reserve`, `release`, `create_temp_file` | Charged to `memory_limit` |
| Control | `is_cancelled`, `report_progress` | As above |
| Files | `file_read`, `file_write`, `file_info`, `file_map`, `file_close` | Files the host opened for a reader (local or through a filesystem), or temp files. `file_map` maps local files read-only when `io_mode` allows and returns NULL otherwise, in which case readers fall back to `file_read` |
| Settings | `get_setting` | The effective value in canonical text form ([settings.md](settings.md#values)) |
| Queries | `query` | Runs a read-only Cypher query on the caller's snapshot and returns an Arrow stream. Allowed only from procedures flagged `HOPGRAPH_PROCEDURE_READS_GRAPH` |

### Readers

A reader adds a container format (architecture §2.2) usable in ingest specs (as the input's `format`), `LOAD FROM`, and attach.

- **Sniffing**: `sniff` gets the file path and its first bytes (at least 64 KiB, or the whole file if shorter) and reports `NONE`, `LOW`, or `HIGH` confidence. The sniffer consults built-in readers and extension readers alike, by `file_extensions` first; two `HIGH` answers for one file are a low-confidence finding naming both formats ([ingest-spec.md](ingest-spec.md#sniffer)).
- **Format names**: `format` matches `[a-z][a-z0-9_]{0,31}`, and `file_extensions` are given without the dot and matched case-insensitively.
- **Opening**: `open` gets a host file handle and the format's options as a JSON object from the ingest spec (`"{}"` when none). Remote files arrive through the same handle, so readers don't know about URLs. The reader owns the handle from then on and closes it with `file_close`, also when `open` fails.
- **Schema**: `schema` returns the Arrow schema of the rows. Readers of typed sources set `HOPGRAPH_READER_HEADERLESS` off and report their native types; the sniffer then infers no types.
- **Scans**: `splits` returns how many independent pieces the file can be scanned in parallel (row groups, byte ranges); `scan` produces one split as an Arrow stream, with projection, conjunctive predicates, and a limit pushed down as hints. The host re-applies every predicate and the limit to what the reader returns, so readers may ignore any of them without affecting results. The projection is not a hint: a NULL `columns` means every column, and otherwise the stream has exactly the listed columns, in that order. Predicate values are borrowed for the call; a reader that keeps them copies them.
- **Random access**: readers that set `HOPGRAPH_READER_RANDOM_ACCESS` implement `row_count` and `take`, which makes their files attachable as virtual columns (architecture §1.4C). Others are always imported. Attached files' fingerprints are computed by the host ([bundle-format.md](bundle-format.md#attached-files)).

### URL schemes

A filesystem adds a URL scheme for remote input (architecture §2.2): `open`, `stat` (size, modification time, ETag), `list` (for globs; NULL if the scheme can't list), and `read_range`. Credentials come from the provider's standard environment and configuration chain, read by the extension; they never pass through the host, settings, or ingest specs. The host adds retries with backoff, parallel range requests, and progress reporting on top of `read_range`, so filesystems implement single attempts.

### Scalar functions

- `bind` receives the argument types and either returns the result type or fails (e.g. `spatial_invalid_argument_type`). One function handles every arity from `min_args` to `max_args` and every argument type it accepts: overload resolution is the function's own.
- `execute` evaluates a batch of `length` rows (up to the morsel size, 2,048, but extensions must accept any length) and returns an array of exactly `length` rows. An argument with `arg_is_constant[i]` set is a length-1 array standing for every row.
- `HOPGRAPH_FUNCTION_DETERMINISTIC` lets the planner fold constant calls and cache results. `HOPGRAPH_FUNCTION_NULL_IN_NULL_OUT` makes the host return null for rows with any null argument without passing those rows' values (they are still present in the arrays, marked null).

### Aggregate functions

- `bind` returns the result type and the size and alignment of one group's state. The host allocates states in its hash tables, charged to `memory_limit`.
- `init` initializes states; `update` applies rows, where row *r* updates `states[r]`; `combine` merges partial states built by different workers; `finalize` produces one result per state; `destroy_states` frees what states own.
- Aggregates must be order-insensitive after `combine`, or document their order dependence and leave `HOPGRAPH_FUNCTION_DETERMINISTIC` unset.
- Spilling: with `HOPGRAPH_AGGREGATE_TRIVIAL_STATE`, states are plain bytes that the host copies and spills with `memcpy`. Otherwise `serialize` and `deserialize` move a state to and from one row of a binary array; an aggregate with neither can't spill and fails with `memory_limit_exceeded` when its hash table reaches the limit.

### Procedures

- `CALL <extension>.<name>(arg1, …)` and `CALL <extension>.<name>({key: value, …})` both bind: the host passes the arguments as a one-row struct array with field names from the signature or the map keys.
- `bind` validates the arguments and returns the output schema, which `YIELD` columns are checked against; `execute` returns the rows as an Arrow stream.
- Procedures read the graph only through `host->query` on the caller's snapshot, with `HOPGRAPH_PROCEDURE_READS_GRAPH` set. They can't write the bundle before 1.0; write access arrives with transactions (M7), as a new flag.

### Index types

Provisional until secondary indexes ship (M7, architecture §1.6). An index type builds an index from `(physical_id, value)` batches into files under a directory the host assigns inside the generation, opens it, and answers lookups with candidate physical IDs. The host intersects lookups with the snapshot's visibility (Delta-Tier entries and tombstones, architecture §1.6), so index types don't implement MVCC. Incremental maintenance hooks are added in M7, by appending fields.

### Built-ins

From M1, every built-in reader (delimited text, JSON Lines, Parquet, Arrow IPC, `.npy`/`.npz`), filesystem (local, and in M2 `http(s)`, `s3`, `gs`, `az`, `hf`), function, aggregate, and procedure is registered through these descriptors (architecture §6.6):

- Built-ins are compiled into the binary and registered statically at startup by the `hopgraph-core` extension registry, with no dynamic loading. They use the same descriptor structs (Rust `#[repr(C)]` mirrors of the header) and the same host table, so every path an extension would exercise is exercised by the built-ins in every test.
- Built-ins register without a name prefix: functions as `lower`, procedures as `hopgraph.algo.pagerank`, readers as `csv`. Extensions can't shadow them.
- A built-in that later moves out of the core into an extension (architecture §6.6 candidates: remote I/O, vector search, RDF import) keeps its names through autoload, so queries don't change.
- The cost is per batch, not per row: a callback through its descriptor costs 3.5 ns, and handing a 2,048-row batch across the Arrow C Stream Interface costs about 1.1 µs for 2 columns and 3.4 µs for 8 (Apple M2, `cargo bench -p hopgraph-core --bench ext_call_overhead`). For 1 billion two-column edges that is about 0.5 CPU-seconds in total.

### Install, load, and signing (post-1.0)

- `CALL hopgraph.install('<name>')` downloads `<name>.hopext` for the running HopGraph version and platform from the official repository into `<cache_directory>/extensions/<hopgraph version>/<platform>/` ([settings.md](settings.md#cache_directory)). `CALL hopgraph.install('<path>.hopext')` installs from a local file, for offline use.
- A `.hopext` file is the dynamic library followed by a trailer: metadata (name, extension version, HopGraph version, platform, ABI version) and an Ed25519 signature over the library and metadata. The host verifies the signature with the public keys compiled into it before loading. Unsigned or foreign-signed extensions load only when the setting `allow_unsigned_extensions` is `true` (added to settings.md when loading ships).
- `CALL hopgraph.load('<name>')` loads an installed extension; Python `db.load_extension(name)` and the CLI `.load` do the same.
- **Autoload**: the binary carries a table of official extensions and their triggers (URL schemes, function and procedure names, reader formats). The first use of a trigger installs (when permitted) and loads the extension, then continues. Autoload never downloads when the session is offline or the setting forbids it; it fails with `extension_not_installed`, naming the install command.
- `CALL hopgraph.extensions()` lists loaded and installed extensions with their versions, items, and origin (built-in, official, local).

### Rust ergonomics

A `hopgraph-extension` crate (post-1.0) wraps the header in safe traits: `ScalarFunction`, `AggregateFunction`, `Procedure`, `Reader`, `Filesystem`, with `arrow-rs` arrays for arguments and results. It converts panics to errors at every entry point, maps `Result` errors to `set_error`, routes allocations through `host->alloc`, and generates `hopgraph_extension_init_v1` from a macro. The core's built-ins use the same traits, which keeps the wrapper honest.

### Errors

| Code | When |
| :--- | :--- |
| `extension_not_installed` | Load or autoload of an extension that isn't installed |
| `extension_invalid` | Missing entry symbol, bad name, unknown flags, malformed descriptor, or a host call the ABI doesn't allow (a bad alignment, a write to an input file) |
| `extension_incompatible` | ABI major or minimum HopGraph version mismatch; names both |
| `extension_conflict` | Name clash with a built-in or loaded extension, or a duplicate item |
| `extension_signature_invalid` | Signature missing or not from a trusted key, with unsigned loading disabled |
| `extension_error` | A callback failed without setting an error, or with a code of its own (in `details.code`) |

| Warning code | When |
| :--- | :--- |
| `extension_warning` | An extension warned with a code of its own; the message names the item and its code |

## Examples

A complete extension adding `text.utf8_length(s)`, the number of code points in a string (a `utf8` Arrow array in, an `int64` array out):

```c
#include <string.h>
#include "extension-abi.h"

static const hopgraph_ext_host *HOST;

static void release_schema(struct ArrowSchema *s) { s->release = NULL; }

static hopgraph_status bind(hopgraph_ext_context *ctx, void *user_data,
                            const struct ArrowSchema *const *arg_types, size_t n_args,
                            struct ArrowSchema *result_type_out, void **bind_state_out) {
  (void)user_data; (void)n_args;
  if (strcmp(arg_types[0]->format, "u") != 0) {
    HOST->set_error(ctx, "text_invalid_argument_type",
                    "text.utf8_length expects a string; cast the argument with toString()", NULL);
    return HOPGRAPH_ERROR;
  }
  memset(result_type_out, 0, sizeof *result_type_out);
  result_type_out->format = "l"; /* int64 */
  result_type_out->name = "";
  result_type_out->flags = ARROW_FLAG_NULLABLE;
  result_type_out->release = release_schema;
  *bind_state_out = NULL;
  return HOPGRAPH_OK;
}

/* One allocation holds the ArrowArray's buffer pointers and the int64 values. */
typedef struct { size_t bytes; const void *buffers[2]; } result_block;

static void release_array(struct ArrowArray *a) {
  result_block *block = (result_block *)a->private_data;
  HOST->free(block, block->bytes, 16);
  a->release = NULL;
}

static hopgraph_status execute(hopgraph_ext_context *ctx, const void *bind_state,
                               const struct ArrowArray *const *args,
                               const uint8_t *arg_is_constant, size_t n_args, int64_t length,
                               struct ArrowArray *result_out) {
  (void)bind_state; (void)n_args;
  const struct ArrowArray *s = args[0];
  const uint8_t *validity = (const uint8_t *)s->buffers[0];
  const int32_t *offsets = (const int32_t *)s->buffers[1] + s->offset;
  const uint8_t *data = (const uint8_t *)s->buffers[2];
  size_t bytes = sizeof(result_block) + (size_t)length * sizeof(int64_t);
  result_block *block = (result_block *)HOST->alloc(ctx, bytes, 16);
  if (block == NULL) return HOPGRAPH_ERROR; /* memory_limit_exceeded is already set */
  int64_t *out = (int64_t *)(block + 1);
  for (int64_t i = 0; i < length; i++) {
    int64_t row = arg_is_constant[0] ? 0 : i;
    int64_t count = 0;
    for (int32_t b = offsets[row]; b < offsets[row + 1]; b++) count += (data[b] & 0xC0) != 0x80;
    out[i] = count;
  }
  block->bytes = bytes;
  block->buffers[0] = validity; /* nulls stay null; valid because of NULL_IN_NULL_OUT */
  block->buffers[1] = out;
  memset(result_out, 0, sizeof *result_out);
  result_out->length = length;
  result_out->null_count = arg_is_constant[0] ? 0 : s->null_count;
  result_out->offset = 0;
  result_out->n_buffers = 2;
  result_out->buffers = block->buffers;
  result_out->release = release_array;
  result_out->private_data = block;
  return HOPGRAPH_OK;
}

static const hopgraph_scalar_function UTF8_LENGTH = {
    .struct_size = sizeof(hopgraph_scalar_function),
    .name = "utf8_length",
    .signature = "(s STRING) -> INT64",
    .description = "Number of Unicode code points in s",
    .min_args = 1,
    .max_args = 1,
    .flags = HOPGRAPH_FUNCTION_DETERMINISTIC | HOPGRAPH_FUNCTION_NULL_IN_NULL_OUT,
    .bind = bind,
    .execute = execute,
};

HOPGRAPH_EXT_EXPORT hopgraph_status hopgraph_extension_init_v1(const hopgraph_ext_host *host,
                                                               hopgraph_ext_registrar *registrar,
                                                               hopgraph_ext_info *info_out) {
  HOST = host;
  *info_out = (hopgraph_ext_info){
      .struct_size = sizeof(hopgraph_ext_info),
      .abi_version = HOPGRAPH_EXT_ABI_VERSION,
      .name = "text",
      .version = "0.1.0",
      .description = "Text utilities",
      .license = "Apache-2.0",
      .min_hopgraph_version = "0.1.0",
  };
  return host->register_scalar_function(registrar, &UTF8_LENGTH);
}
```

The validity buffer is shared with the argument here for brevity. That is valid only when the argument's `offset` is 0 and only while the argument array lives, which the host guarantees for the duration of the query batch but not beyond; a general extension copies the bitmap, shifted by the offset.

A reader registration, abridged to the descriptor:

```c
static const char *const GEOJSON_EXTENSIONS[] = {"geojson", NULL};

static const hopgraph_reader GEOJSON = {
    .struct_size = sizeof(hopgraph_reader),
    .format = "geojson",
    .description = "GeoJSON FeatureCollection: one row per feature",
    .file_extensions = GEOJSON_EXTENSIONS,
    .flags = 0,                 /* not attachable: always imported */
    .sniff = geojson_sniff,     /* HIGH if the head parses as {"type": "FeatureCollection" */
    .open = geojson_open,
    .schema = geojson_schema,
    .splits = geojson_splits,   /* 1: GeoJSON can't be split without a full pass */
    .scan = geojson_scan,
    .close = geojson_close,
};
```

Used from an ingest spec as `{"path": "parcels.geojson", "role": "nodes", "format": "geojson", "id": "parcel_id"}` once the extension is loaded.

## Open questions

1. **Graph access for extensions** (ARCH, QRY): procedures read the graph only through Cypher. Algorithm extensions need batch neighbor access over the stored CSR and the decoded cache (architecture §4.6); design that API with the post-1.0 vertex-program work (PLAN T7).
2. **Ingest-spec formats** (ING): ingest-spec.md's `format` enum lists the built-in formats. When loading ships, the schema accepts registered extension formats and their options object; decide whether options live in a field named after the format (as `csv` does) or in a generic `options` field.
3. **Signing keys and repository** (INFRA): key rotation, revocation, and the repository layout are decided when install ships.
4. ~~**Host table versioning in Rust**~~: resolved in M1-02 ([#71](https://github.com/jasonsgraham/hopgraph/issues/71)). Built-ins implement safe Rust traits and call through the C descriptors and host table, like extensions; the measured cost is under [Built-ins](#built-ins).

## Differences from architecture.md

Resolved in architecture.md by M0-43 ([#33](https://github.com/jasonsgraham/hopgraph/issues/33)); kept as the record of what changed:

| Architecture | This spec | Resolution |
| :--- | :--- | :--- |
| §6.6: "registers readers (containers, URL schemes), scalar and aggregate functions, procedures, and index types" | Same six points, plus the host services (memory, temp files, cancellation, progress, settings, queries) extensions depend on | Add the host-services sentence to §6.6 |
| §6.6: extensions "load" | Loaded once per process, never unloaded | Add to §6.6 |
| §6.6: "downloads a signed build" | `.hopext` with an Ed25519 trailer; `allow_unsigned_extensions` setting | Add the format and setting to §6.6; settings.md gains the setting when loading ships |
| §3.1 procedure list has no extension procedures or `hopgraph.extensions()` | Extension items are namespaced `<extension>.<name>`; `CALL hopgraph.extensions()` lists them | Add to §3.1 |
| §6.6 says nothing about naming | Built-ins unprefixed and unshadowable; extensions namespaced | Add to §6.6 |
