# Settings

- **Status**: draft
- **Owner**: PY
- **Issue**: #8 (M0-10)
- **Architecture sections**: §6.5 (settings), §1.3 (memory and I/O), §2.3 (sniffer), §3.3C (SIMD tiers), §4.2 and §4.5 (algorithms), §5.2 (WAL), §6.2–§6.3 (CLI, Python), §7.2 (explorer)

## Scope

This spec defines every setting HopGraph exposes: its name, type, default, legal values, when it can change, and the milestone it ships in. It also defines how values are written, where they can come from, which source wins, how they are listed, and every validation error.

Out of scope:

- **Open parameters**: `path` and `read_only` choose what is opened, not how the engine behaves, so they are arguments of `connect()` and the CLI rather than settings. They can't come from the environment.
- **Per-call operation options** such as `random_seed`, `max_iterations`, `max_edges`, or `orientation` (architecture §4.2): they belong to one operation and have no session value. Only the settings marked **call** below can also be overridden per call.
- **REPL display state** (`.mode`, `.maxrows`, `.maxwidth`, `.timer`, `.output`): CLI presentation, not engine settings.
- **Explorer launch options** (`allow_writes`, bind address, port): arguments of `db.ui()` and `hopgraph ui`.
- **Ingest options** (`reorder`, `topology_encoding`, `on_error`, …): fields of the ingest spec ([ingest-spec.md](ingest-spec.md)), stored with the data they produced.

## Specification

### Model

- A **session** is one open connection: `hopgraph.connect()`, the module-level default connection, a CLI invocation, or a C ABI handle. Settings belong to the session. Two sessions in one process, even on the same bundle, have independent values.
- Settings are never persisted in a bundle and never read from one.
- There is no configuration file. Durable preferences are environment variables.

### Settings

**Changeable** says when a value can be set:

- **open**: only when the session opens (connect arguments, CLI flags, environment). Setting it later fails with `setting_not_changeable`.
- **session**: at open, or at any time through the session-level sources. A change applies to operations that start after it; running operations keep the value they started with.
- **call**: as **session**, and it can also be overridden for a single call.

| Setting | Type | Default | Legal values | Changeable | Ships |
| :--- | :--- | :--- | :--- | :--- | :--- |
| `memory_limit` | size | 75% of available memory | 64 MiB up to any size; a percentage of available memory | session | M1 |
| `threads` | integer | Available CPUs | 1–4096 | call | M1 |
| `temp_directory` | path | See below | A writable directory, or one that can be created | session | M1 |
| `io_mode` | enum | `mmap` | `mmap` (the only value in v0; [decision 0008](../decisions/0008-io-mode.md)) | open | M1 |
| `progress` | enum | `auto` | `auto`, `on`, `off` | call | M1 |
| `sniff_strict` | boolean | `true` | `true`, `false` | call | M1 |
| `simd_tier` | enum | Highest tier the CPU supports | Tiers at or below the detected tier | session | M1 |
| `cache_directory` | path | Platform cache directory | A writable directory, or one that can be created | call | M4 |
| `decoded_cache` | enum | `auto` | `auto`, `off` ([decision 0009](../decisions/0009-topology-encoding.md)) | session | M5 |
| `ui_element_budget` | integer | 50,000 | 100–200,000 | session | M6 |
| `durability` | enum | `full` | `full`, `relaxed` | session | M7 (1.0) |

A setting doesn't exist before the milestone it ships in: naming it earlier fails with `setting_unknown`.

#### `memory_limit`

Caps the session's engine allocations (architecture §1.3): hash tables, sort and ingest buffers, algorithm working arrays, the decoded-topology cache, and the virtual-column page cache. Operations that can spill do so to `temp_directory` at the limit; one that can't fails with `memory_limit_exceeded`, which names the setting, the requested amount, and the operation.

- **Available memory** is the smaller of physical RAM and the memory limit imposed on the process: the cgroup limit on Linux (`memory.max` for cgroup v2, `memory.limit_in_bytes` for v1) and the job-object limit on Windows. It is measured once, when the session opens.
- A percentage (`"50%"`) is resolved to bytes when it is set. The stored value, the listing, and every error report bytes.
- Values above available memory are accepted with the warning `memory_limit_above_available`.
- Lowering the limit below the session's current reservations succeeds. Running operations aren't interrupted; new reservations spill or fail until usage drops below the limit.
- Each session's limit is enforced on its own. Sessions in one process don't share a budget: two sessions with the default limit can together reserve 150% of available memory. Set `memory_limit` on each session when opening several. (Open question 1.)

#### `threads`

The most worker threads the session's operations (queries, ingest, algorithms) run at once.

- **Available CPUs** is the number of logical CPUs the process may use: the affinity mask, capped by the cgroup CPU quota on Linux rounded up to a whole CPU, and the job-object limit on Windows. On machines with performance and efficiency cores, all count.
- Values above the available CPUs are accepted, with the warning `threads_above_available`.
- A session's operations together never run more than `threads` workers at once; an operation with a per-call override runs at most that many workers of its own. Worker threads come from one pool per process, shared by every session ([decision 0003](../decisions/0003-morsel-scheduler.md)); it starts with one worker per available CPU and grows when a `threads` value asks for more.
- Algorithms (architecture §4.2), ingest, and queries accept a per-call `threads` override.

#### `temp_directory`

Spill files, session-scoped derived relationship types (architecture §4.4), and temporary databases.

| Session | Default |
| :--- | :--- |
| Read-write bundle | `<bundle>/tmp/` |
| Read-only bundle | `<os temp>/hopgraph/` |
| Temporary database | `<os temp>/hopgraph/` |

`<os temp>` is `$TMPDIR` (or `/tmp`) on Linux and macOS, and `GetTempPath2` on Windows.

- Each session creates its own subdirectory, `hopgraph-<pid>-<random>/`, under `temp_directory` and deletes it on close. A session that opens a directory also deletes leftover `hopgraph-<pid>-*` subdirectories whose process no longer exists.
- A temporary database lives in the session subdirectory and is fixed when the session opens. Changing `temp_directory` later moves future spill files only.
- `~` at the start of the value is expanded. A relative path is resolved against the current directory when it is set, and the absolute path is stored.
- The directory is created if missing. It must be writable, or the value is rejected with `setting_invalid_value`.
- The bundle format (M0-12) reserves `tmp/` in the bundle directory, outside every generation, unchecksummed, and emptied by the read-write lock holder on open.

#### `io_mode`

How the session reads bundle and attached files (architecture §1.3). `mmap` maps them, gives random-access hints for neighbor lists and feature columns, asks for a frontier or batch ahead of reading it, and scans files larger than free memory with positioned reads; each operator picks its path by access pattern ([decision 0008](../decisions/0008-io-mode.md)). It is the only value in v0: the M0 I/O study found no workload where an engine-managed cache (`buffered`) won, and `auto` is the operators' rule inside `mmap`, not a value. The setting stays so that a later mode is a new value. The mode binds when files are opened, so it can only be set at open.

#### `progress`

Whether long operations render progress: a bar on stderr in the CLI and in Python scripts, and a widget in Jupyter.

- `auto` renders it when the session is interactive: the CLI or Python process has a terminal on stderr, or Python runs in an IPython or Jupyter kernel.
- `on` always renders it; `off` never does.
- Progress callbacks registered through the C ABI and the explorer's progress events are delivered whatever this setting says. It controls only HopGraph's own rendering.

#### `sniff_strict`

When `true`, a low-confidence sniffer guess fails the sniff-and-ingest call with `ingest_ambiguous`, which names the field, the evidence, and the override that resolves it (architecture §2.3; [ingest-spec.md](ingest-spec.md#sniffer)). When `false`, the guess is applied and reported as a warning. `db.sniff()` and `hopgraph sniff` never fail on low confidence: they return the guess flagged.

#### `simd_tier`

The kernel tier used for the session's plans and ingest parsing (architecture §3.3C). The CPU is probed once per process; the detected tier is the default and the ceiling. Lowering it is for testing and diagnosis, and CI runs every kernel test at each lower tier through `HOPGRAPH_SIMD_TIER`.

| Architecture | Tiers, highest first | Required CPU features |
| :--- | :--- | :--- |
| x86-64 | `avx512` | AVX-512 F, BW, VL, VBMI, VBMI2, VPOPCNTDQ; VPCLMULQDQ |
| | `avx2` | AVX2, BMI1, BMI2, LZCNT, POPCNT, PCLMULQDQ |
| | `sse42` | SSE4.2, POPCNT, PCLMULQDQ |
| | `fallback` | None (portable code) |
| arm64 | `neon` | Advanced SIMD (NEON) and PMULL |
| | `fallback` | None (portable code) |

The feature sets are provisional until M1 writes the first kernels (open question 3). Setting a tier the CPU lacks, or another architecture's tier, fails with `setting_not_available`. A change applies to plans compiled after it; the plan cache is keyed by tier.

#### `cache_directory`

Where `hopgraph.datasets` stores downloads (architecture §6.8): `$XDG_CACHE_HOME/hopgraph` (or `~/.cache/hopgraph`) on Linux, `~/Library/Caches/hopgraph` on macOS, and `%LOCALAPPDATA%\hopgraph\cache` on Windows. Path rules are those of `temp_directory`. `hopgraph.datasets.load()` and `get` accept a per-call `cache_directory`.

#### `decoded_cache`

Whether iterative algorithms decode a compressed partition once into a fixed-width in-memory copy and reuse it across iterations (architecture §4.5). `auto` decodes for iterative algorithms when the copy fits within the remaining `memory_limit`, and never for single traversals; `off` streams the compressed form on every iteration ([decision 0009](../decisions/0009-topology-encoding.md)). With the default `topology_encoding: fixed`, there is nothing to decode.

#### `ui_element_budget`

The most nodes plus edges the explorer server sends to the browser for one view (architecture §7.2). The server enforces it, and requests that would exceed it get capped results with the overflow reported. The upper bound is the largest size the renderer spike measured: cosmos.gl held 60 fps at 200,000 elements on the M2 and on a 2012 HD 4000 ([decision 0007](../decisions/0007-graph-renderer.md)). Raising it once larger sizes are measured is a compatible change.

#### `durability`

The WAL `fsync` policy (architecture §5.2): `full` syncs at every commit; `relaxed` syncs at most every 100 ms (interval provisional, open question 4), for pipelines that can replay their input. A change applies from the next commit. It has no effect on generation writes, which are always synced before they report success, or on read-only sessions.

### Values

Every source carries a value as text (environment variables, CLI flags, REPL commands, the C ABI) or as a typed value (Python, Cypher). Bindings convert typed values to text, and one parser in the core applies the same rules to every source.

| Type | Accepted | Canonical form |
| :--- | :--- | :--- |
| integer | Decimal digits with an optional leading `-`. Python `bool` and `float` are rejected, not converted | `4` |
| boolean | `true`/`false`, `on`/`off`, `1`/`0`, case-insensitive; Python `bool` | `true` |
| enum | One of the listed values, case-insensitive | Lowercase value |
| size | Bytes as an integer; a number (integer or decimal) and a unit; or a percentage of available memory (`memory_limit` only). Units, case-insensitive, with an optional space: `B`; `KB`, `MB`, `GB`, `TB` (powers of 1000); `KiB`, `MiB`, `GiB`, `TiB` (powers of 1024). Fractional byte counts round down | The value in the largest unit that represents it exactly, binary units first, then decimal, then `B`: `12 GiB`, `500 MB`, `123457 B` |
| path | A path string, or Python `os.PathLike` | Absolute path |

Setting names are matched case-insensitively, with `-` treated as `_`. The canonical name is lowercase snake_case.

### Sources and precedence

A session's effective value comes from the highest-precedence source that supplied one:

| Precedence | Source | Forms |
| :--- | :--- | :--- |
| 1 (highest) | **Per-call override** (**call** settings only) | A keyword argument named after the setting: `g.algo.pagerank(threads=2)`, `db.ingest(spec, threads=2, sniff_strict=False)`, `hopgraph.datasets.load("cora", cache_directory=…)`; the `threads` key of a Cypher procedure's config map |
| 2 | **Session value** | `db.set(name, value)`; `hopgraph.set(name, value)` (default connection); `CALL hopgraph.set(name, value)`; REPL `.set <name> <value>`; C ABI `hopgraph_set` |
| 3 | **Open argument** | `hopgraph.connect(path, **settings)`; `hopgraph.read_graph(…, settings={…})`; CLI flags `--<name-with-dashes> <value>` (e.g. `--memory-limit 8GB`); C ABI open configuration |
| 4 | **Environment** | `HOPGRAPH_<NAME>`, the setting name uppercased (e.g. `HOPGRAPH_MEMORY_LIMIT=8GB`), read when the session opens |
| 5 (lowest) | **Default** | The table above |

Rules:

- A per-call override applies to that call only and doesn't change the session value. Overriding a setting that isn't **call** fails with `setting_not_changeable`.
- `db.reset(name)`, `hopgraph.reset(name)`, `CALL hopgraph.reset(name)`, REPL `.reset <name>`, and C ABI `hopgraph_reset` drop the session value, so the open argument, environment, or default applies again. Resetting an **open** setting fails with `setting_not_changeable`.
- The environment is read at each session open, not continuously. An empty variable (`HOPGRAPH_THREADS=`) counts as unset.
- `HOPGRAPH_` variables that aren't setting names are ignored, because other tools use the prefix (`HOPGRAPH_LIBRARY` in the Python loader, `HOPGRAPH_DATA` in the benchmark scripts). Exception: a variable within edit distance 2 of a setting's variable gets the warning `environment_variable_unknown` with a suggestion, once per process.
- CLI setting flags are accepted before or after the subcommand, and no subcommand may define a flag with a setting's name.
- The module-level default connection (`hopgraph.query`, `hopgraph.set`) takes its open values from the environment and defaults only. `hopgraph.read_graph` creates its own temporary database, configured with its `settings` mapping.

### Validation

- Values are validated when they are set: at open for open arguments and environment variables, at the call for session values and per-call overrides.
- An open validates all its values first, and if any is invalid, the open fails and reports every invalid value in one error. A partial set is never applied. With several invalid values the error's message is `<n> invalid settings`, its code is the first invalid value's, and each value's own error is listed under it.
- A rejected session value or override leaves the previous value in place.
- Warnings never block. Python raises them as `hopgraph.HopGraphWarning` through the `warnings` module; the CLI prints them to stderr; Cypher returns them as notifications on the result.

### Listing

`db.settings()`, `hopgraph.settings()`, `CALL hopgraph.settings()`, and REPL `.settings` return one row per setting that exists in the running version, in the order of the settings table:

| Column | Type | Meaning |
| :--- | :--- | :--- |
| `name` | string | Canonical name |
| `value` | string | Effective value, in canonical form |
| `default` | string | The default in canonical form, resolved for this session (`12 GiB`, not `75%`) |
| `source` | string | `session`, `open`, `environment`, or `default` |
| `changeable` | string | `open`, `session`, or `call` |
| `environment_variable` | string | `HOPGRAPH_<NAME>` |
| `description` | string | One line |

The result is an ordinary query result (`.df()`, `.pl()`, `.arrow()`, `.show()`).

### Errors

Every error and warning has a stable code, which bindings expose (`err.code` in Python, the error's `code` in the C ABI and the explorer API) and tests assert on. In Python, setting errors raise `hopgraph.SettingError`, a subclass of `ValueError`. In the CLI an invalid flag or environment variable exits with status 2. Messages follow the pattern *what is wrong; why; how to fix it*.

| Code | When | Message template |
| :--- | :--- | :--- |
| `setting_unknown` | The name isn't a setting in this version | `unknown setting 'thread'. Did you mean 'threads'? List settings with hopgraph.settings().` (the suggestion appears when a setting is within edit distance 3) |
| `setting_invalid_value` | Parsing or type check failed | `invalid value 'eight' for setting 'threads' (from HOPGRAPH_THREADS): expected an integer from 1 to 4096.` The source is named when it is the environment or a CLI flag |
| `setting_out_of_range` | A number outside the legal range | `memory_limit 16 MiB is below the minimum of 64 MiB.` |
| `setting_not_changeable` | Setting or resetting an **open** setting after open | `io_mode can only be set when the session opens. Reopen with hopgraph.connect(path, io_mode='mmap') or set HOPGRAPH_IO_MODE.` |
| `setting_not_available` | Legal value this machine can't honour | `simd_tier 'avx512' is not supported by this CPU (detected: avx2). Choose avx2, sse42, or fallback.` |
| `memory_limit_exceeded` | An operation that can't spill reaches the limit | `<operation> needs 3.2 GiB but memory_limit leaves 1.1 GiB of 12 GiB. Raise memory_limit, or <operation-specific hint>.` |

| Warning code | When |
| :--- | :--- |
| `memory_limit_above_available` | `memory_limit` exceeds available memory |
| `threads_above_available` | `threads` exceeds available CPUs |
| `environment_variable_unknown` | A `HOPGRAPH_` variable is a near miss of a setting's variable |

## Examples

Python, with sources at every level:

```python
import os, hopgraph

os.environ["HOPGRAPH_THREADS"] = "6"                       # environment
db = hopgraph.connect("graph.hop", memory_limit="8GB")     # open argument
db.set("threads", 4)                                       # session value
g = db.graph(rel_types=["FOLLOWS"])
g.algo.pagerank(threads=2).stream()                        # per-call override: 2 threads
g.algo.wcc().stream()                                      # session value: 4 threads
db.reset("threads")                                        # environment again: 6 threads
db.set("io_mode", "mmap")                                  # SettingError: setting_not_changeable
```

`db.settings()` for that session after the reset, on a 16 GiB machine with 8 CPUs (abridged):

| name | value | default | source | changeable |
| :--- | :--- | :--- | :--- | :--- |
| memory_limit | 8 GB | 12 GiB | open | session |
| threads | 6 | 8 | environment | call |
| temp_directory | /work/graph.hop/tmp | /work/graph.hop/tmp | default | session |
| io_mode | mmap | mmap | default | open |
| progress | auto | auto | default | call |
| sniff_strict | true | true | default | call |
| simd_tier | neon | neon | default | session |

Cypher and the CLI:

```console
$ HOPGRAPH_SIMD_TIER=fallback hopgraph graph.hop --memory-limit 50% -c "CALL hopgraph.settings()"
$ hopgraph graph.hop
hopgraph> .set threads 2
hopgraph> CALL hopgraph.set('sniff_strict', false);
hopgraph> .reset threads
```

An open with two invalid values reports both:

```console
$ HOPGRAPH_THREADS=0 hopgraph graph.hop --io-mode fast
error: 2 invalid settings
  threads 0 (from HOPGRAPH_THREADS) is below the minimum of 1.
  invalid value 'fast' for setting 'io_mode' (from --io-mode): expected one of mmap.
$ echo $?
2
```

## Open questions

1. **Process-wide memory budget** (PY, STOR): should a process with several sessions share one budget, as DuckDB instances don't? Per-session limits are simple but let sessions oversubscribe together. Decide before M4, when the default connection makes several sessions per process common.
2. **Remote I/O settings** (INFRA): timeouts, retry counts, and concurrency for remote inputs (architecture §2.2). Decide in M2 with the remote readers; [decision 0006](../decisions/0006-remote-io-client.md) chose the client (object_store).
3. **SIMD tier definitions** (STOR, QRY): the feature sets above are provisional until the M1 kernels exist; SVE on arm64 is post-1.0.
4. **Relaxed durability interval** (STOR): a fixed 100 ms, or a `durability_interval` setting? Decide in M7.
5. **Write-path thresholds** (STOR): the Delta-Tier checkpoint size, the compaction tombstone ratio, and the patch share that triggers materialization (architecture §1.4G, §5.5) may become settings in M7. They will be added to this spec then.

## Differences from architecture.md

Resolved in architecture.md by M0-43 ([#33](https://github.com/jasonsgraham/hopgraph/issues/33)); kept as the record of what changed:

| Architecture | This spec | Resolution |
| :--- | :--- | :--- |
| §6.5 lists sources, not their precedence | Precedence: per-call > session value > open argument > environment > default | Add the precedence to §6.5 |
| §6.5 has no reset | `db.reset`, `hopgraph.reset`, `CALL hopgraph.reset`, `.reset`, `hopgraph_reset` | Add to §6.3, §6.5, and §3.1's procedure list |
| §6.3 has no module-level `set`/`settings`, and `read_graph` takes no settings | `hopgraph.set`, `hopgraph.settings`, `hopgraph.reset` act on the default connection; `read_graph(…, settings={…})` | Add to §6.3 |
| §6.5 `progress`: "On in interactive sessions" | Enum `auto` / `on` / `off`, with "interactive" defined | Update the §6.5 row |
| §6.5 `threads`: "All cores"; `memory_limit`: "75% of physical RAM" | Available logical CPUs and available memory, both honouring cgroup and job-object limits | Update §6.5 and §1.3 |
| §6.5 has no `decoded_cache` | `decoded_cache` (`auto`, `off`), decided by [decision 0009](../decisions/0009-topology-encoding.md) | Added to §6.5 and §4.5 in M0-41 |
| §3.3C: tiers "selected at startup" | Detected once per process; selected per session at plan time, below the detected ceiling | Reword §3.3C |
| §1.0 bundle entries have no temp directory | `tmp/` reserved for spill files of read-write sessions | Add to §1.0 and to the bundle-format spec (M0-12) |
| §6.5 `temp_directory` doesn't mention session subdirectories | Per-session `hopgraph-<pid>-<random>/` with stale-directory cleanup | Add to §6.5 |
