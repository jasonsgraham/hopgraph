# Benchmark harness

- **Status**: v0 (M0-15, [#13](https://github.com/jasonsgraham/hopgraph/issues/13))
- **Owner**: PERF
- **Code**: [`run`](run), [`report`](report), [`harness/`](harness/) (Python 3.11+, standard library only, follows [specs/python-runtime.md](../specs/python-runtime.md))

The harness runs **scenarios**, measures them the same way on every machine, appends each run to the committed **results history**, and reports the history against [Performance Targets](../PLAN.md#performance-targets). Datasets come from [`datasets/`](datasets/README.md); machines and their hygiene rules from [`machines.md`](machines.md).

```console
$ bench/run --list                              # scenarios, cache modes, suites
$ bench/run scan-wc-livejournal                 # run and record (cold and warm)
$ bench/run --suite nightly                     # every scenario in a suite (the nightly workflow)
$ bench/run --suite baselines --wait-idle 30    # unattended: wait up to 30 min per run for hygiene to pass
$ bench/run scan-wc-livejournal --cache warm --reps 2 --no-history   # try things out; records nothing
$ bench/report > report.md                      # targets and latest runs, Markdown
```

Exit codes: `0` success; `1` a run failed (its result is not recorded); `2` usage or scenario error; `3` this machine may not record (see [Recording](#recording)).

## Scenario format

One TOML file per scenario: `bench/scenarios/<id>.toml`, where `<id>` is the scenario's name in the history. Unknown keys are errors.

| Key | Required | Meaning |
| :--- | :--- | :--- |
| `description` | ✓ | One line |
| `system` | ✓ | What is measured: `hopgraph`, or the baseline (`networkit`, `gapbs`, `kuzu`, …) |
| `suites` | ✓ | Suites that include it (`nightly`, `sample`, …); may be empty |
| `command` | ✓ | argv, one string per argument, expanded with the placeholders below. No shell: a scenario that needs a pipeline runs a script |
| `cache` | ✓ | Cache modes to run, a subset of `["cold", "warm"]`; each mode is a separate run |
| `inputs` | | `name = "<datasets.lock path>"`. Only pinned paths are allowed; the harness checks that each exists, and that a file has its pinned size (`fetch` verifies the hashes) |
| `artifacts` | | `[artifacts.<name>]` with `path` (a directory under the data directory), `files` (the files under it the command reads), `from` (the `datasets.lock` paths it is built from), `build` (the command that makes it, shown when it is missing), and `identity` (one of `files`, small and unique per build, such as a build manifest). For data built from pinned inputs, such as CSR builds. Artifact files take part in cache control like inputs |
| `work.bytes` | | Input and artifact names whose sizes are the bytes processed, for `bytes_per_s` and `*_per_byte` |
| `work.edges` | | Edge count, or a dataset name from `datasets.toml`, for `edges_per_s` and `*_per_edge` |
| `reps` | | Measured repetitions per mode (default 5) |
| `warmups` | | Unmeasured runs before warm repetitions (default 1) |
| `timeout_s` | | Per repetition (default 3600); the whole process group is killed after it |
| `sample_ms` | | Memory sampling interval (default 10) |
| `threads` | | Recorded with the run, exported as `HOPGRAPH_BENCH_THREADS`, and available as `{threads}` |
| `counters` | | `false` turns hardware counters off (default `true`) |
| `env` | | Extra environment variables, expanded with the placeholders |
| `version_command` | | argv whose output is recorded as the measured system's version (baselines) |
| `expect.exit_code` | | Required exit code (default 0) |
| `expect.stdout_regex` | | Every repetition's stdout must match (multiline search); this is the correctness check |
| `expect.outcomes` | | Outcomes recorded as results instead of failing the run: `["ok"]` (default), plus `"memory_limit"` and/or `"timeout"` |
| `memory_limit_gb` | | Kill the process tree when its sampled non-file-backed memory exceeds this many GiB; the repetition's `outcome` is `memory_limit` |
| `report.stdout` | | `name = "regex"` with one capture group: a number read from stdout and recorded as `reported.<name>` (for tools that only print their timings, like GAPBS) |

Placeholders: `{input.<name>}` (absolute path of an input, or an artifact's directory), `{data}` (the data directory), `{repo}`, `{scratch}` (an empty directory on the data volume, created per repetition and deleted after it), `{metrics}` (the metrics file path, also in `HOPGRAPH_BENCH_METRICS`), `{threads}`. Literal braces are doubled. Commands run from the repository root with `HOPGRAPH_DATA` set.

**Reported metrics.** A command may write a JSON object of numbers to `$HOPGRAPH_BENCH_METRICS` (for example `{"p95_2hop_ms": 14.2, "bundle_bytes": 9.1e9}`), or print them for `report.stdout` to capture. They are recorded per repetition as `reported.<name>` and summarized like measured metrics. Latency distributions, sizes, quality numbers (recall, estimate error), and algorithm time without loading (`reported.kernel_s`) come in this way.

## Running

For each scenario and cache mode, `bench/run`:

1. Takes a full machine fingerprint (`machines/machine fingerprint`) and runs the hygiene check for the profile (`--profile acceptance`, the default, or `gate`).
2. Checks whether it may record (below). If it may not, it stops with exit code 3 unless `--no-history` was given.
3. Resolves inputs against `datasets.lock` and checks that every artifact file exists, runs `version_command`, and creates `bench/results/raw/<run id>/` for stdout, stderr, and metrics files (not committed).
4. **Warm**: reads every input once, then runs `warmups` unmeasured repetitions. **Cold**: before every repetition, `sync` and drop the page cache: `sudo -n purge` on macOS, `drop_caches` through `sudo -n tee` on Linux. Without that sudo rule, Linux falls back to `posix_fadvise(POSIX_FADV_DONTNEED)` on the inputs; macOS has no such fallback, and cold runs fail with the setup command ([machines.md](machines.md#macos-ref-mac)).
5. **Verifies the cache state** before each repetition: it maps every input and counts resident pages with `mincore`, which faults nothing in. A cold repetition needs at most 1% of input pages resident, a warm one at least 99%. Otherwise the run fails. This catches a cache drop that did not work, and inputs that don't fit in free memory (warm runs of larger-than-RAM inputs are an error, not a slow result). The fraction is recorded per repetition as `inputs_resident`. Windows has no such query: there it is null and the state is not verified.
6. Runs and measures `reps` repetitions (below). Each repetition's `outcome` is `ok`, `memory_limit`, or `timeout`. An outcome the scenario doesn't list in `expect.outcomes` fails the run, as does an `ok` repetition that exits with the wrong code, fails `expect.stdout_regex`, or lacks a `report.stdout` metric. An expected `memory_limit` or `timeout` is recorded with its peak memory and time, and has no reported metrics.
7. Summarizes every metric over the repetitions (median, min, max, median absolute deviation) and appends the run to the history.

### Recording

A run is appended to the history only if all of these hold, so every recorded result is reproducible and comparable:

- The machine matches a registered `machines/<id>.json`: hardware model, CPU model, physical core count, and memory.
- Its OS hasn't changed since that file was recorded; otherwise re-record it first ([machines.md](machines.md#reachability)).
- The hygiene check passes for the profile.
- The working tree is clean outside `bench/results/`. The run records the commit and its tree hash; the tree hash survives rebase merges, the commit hash may not.
- The scenario's own `reps` are used (`--reps` needs `--no-history`).

## Measurements

| Metric | macOS | Linux | Windows |
| :--- | :--- | :--- | :--- |
| `wall_s` | Process spawn to exit, `perf_counter` | Same; under `perf stat`, which adds perf's start-up (a few ms) | Same |
| `user_s`, `sys_s` | `wait4` rusage: the process and its waited-for descendants | Same | The job object's accounting: every process of the tree |
| `peak_rss_bytes` | Root process: the kernel's exact lifetime peak `phys_footprint`, read from the zombie (`waitid(WNOWAIT)`, then `proc_pid_rusage` RUSAGE_INFO_V6) before it is reaped. Descendants: their `phys_footprint`, sampled every `sample_ms` and summed with the root's | `RssAnon + RssShmem` from `/proc/<pid>/status`, sampled every `sample_ms` over the process tree (`/proc/<pid>/task/*/children`) and summed | The job object's `PeakJobMemoryUsed`: the tree's exact peak committed private memory. The command starts suspended and joins the job before it runs, so its descendants are in the job too |
| `cycles`, `instructions` | The root process's lifetime counts from `proc_pid_rusage` (the kernel's per-task PMU counters; no root needed), plus the performance-core share (`counters.p_cycles`, `p_instructions`) and energy (`counters.energy_j`) | `perf stat -e cycles,instructions`, inherited by the whole tree; `cycles:u,instructions:u` when `perf_event_paranoid` is 2 | None: user mode has no per-process counters |
| `*_per_byte`, `*_per_edge`, `bytes_per_s`, `edges_per_s` | From `work`; counter ratios only when the counters are complete | Same | Same |

**Peak memory** is the process tree's peak resident memory **not backed by files**: anonymous memory (heap, stacks, anonymous maps) and shared memory, counted on both OSes. File-backed pages, clean or dirty, are not counted: macOS's `phys_footprint` excludes them, and so does `RssAnon + RssShmem` on Linux. This is the memory a run can't give back under pressure without swapping. It is the `memory_limit` budget the targets mean. Linux records the tree's summed `VmHWM` (peak RSS including file pages) as `counters.vm_hwm_bytes` for reference. Sampling can miss a peak shorter than the interval: exact on macOS for single-process runs and on Windows, within one interval elsewhere. Windows counts commit rather than resident pages, so memory a process commits but never touches counts there and nowhere else; mapped files are excluded, as on the other OSes.

**Counter completeness.** `counters.complete` is true when the counters cover every process of the run: always under `perf stat` on Linux, and on macOS only when the run spawned no descendants. Otherwise, or when counters are unavailable (no `perf`, `perf_event_paranoid` above 2, a VM without a PMU), the counters are recorded as missing with `counters.reason`, and wall time is the only speed measure.

## Results history

`bench/results/history/<machine>.jsonl`, committed, one JSON object per line per run. The **run id** `<UTC start>-<scenario>-<cache>` (e.g. `20261213T101500Z-scan-wc-livejournal-warm`) is what decision records and PRs cite.

| Field | Content |
| :--- | :--- |
| `schema` | `1` |
| `run_id`, `started_at`, `machine`, `profile` | Identity |
| `scenario`, `scenario_sha256`, `system`, `suites`, `cache`, `version` | What ran; the scenario file's hash pins its exact definition |
| `params` | `threads`, `warmups`, and the expanded `command` |
| `inputs` | Per input: its `datasets.lock` path and pin (size and SHA-256 or tree hash). Per artifact (`"artifact": true`): its path, each file's size, the SHA-256 of its `identity` file, and the pins of its `from` inputs. Artifacts are not hashed whole: rebuilding one changes its identity file, and the sources pin what it was built from |
| `work` | `bytes` and `edges` |
| `cache_method` | How the cache was dropped or warmed |
| `fingerprint` | The full machine fingerprint, stable specs and current state (load, free space, power, Python runtime) |
| `hygiene` | Every hygiene rule's status |
| `git` | `commit`, `tree`, `dirty` |
| `reps` | Per repetition: `outcome`, the measurements above, `inputs_resident`, `counters`, `reported` metrics |
| `summary` | Per metric: `median`, `min`, `max`, `mad` |

## Targets and report

[`targets.toml`](targets.toml) has one `[[target]]` per row of PLAN.md's Performance Targets table, with the row's first three cells verbatim. The harness tests fail when the two drift apart. Each target lists the `basis` runs it was calibrated from (M0-42; the tests check that each is recorded and PLAN's Basis column summarizes them), the `scenarios` that measure it, the `cache` mode compared, and machine-checkable `checks`: absolute bounds on a summary metric, or a ratio to a baseline's median, optionally from another machine (`baseline_machine = "secondary"` for the 64 GB NetworKit comparisons). The baseline is a named scenario (`baseline`), or, for rows that cover many algorithms and datasets, the scenario named like the measured one with its system swapped (`baseline_system = "gapbs"`: `hopgraph-wcc-com-Orkut` is compared with `gapbs-wcc-com-Orkut`). Algorithm rows compare `reported.kernel_s`. Memory and size bounds are in GiB (2^30 bytes). The cache mode is warm except where the basis was measured cold: ingest against Kùzu, reopen, larger-than-RAM feature fetch, and the 16 GB PageRank and WCC rows. The algorithm baselines and their coverage of the catalog are in [`baselines/`](baselines/README.md) (M0-31).

`bench/report` prints, per target and machine, **pass**, **FAIL**, **no result** (a scenario exists but hasn't run there), or the milestone a scenario needs. Below that, it prints the latest run of every scenario.

## Tests

```console
$ python3 -m unittest discover -s bench/harness -t bench -v
```

They cover memory measurement (a child's touched memory is counted, mapped file pages and the harness's own memory are not, descendants are included), counters that scale with work, timeouts that kill the process group, exit codes, `perf stat` output parsing (including hybrid CPUs and unsupported events), cache warming and dropping with residency verification, scenario validation, end-to-end runs with reported metrics and correctness checks, target evaluation, the PLAN.md sync, and the recording gate. CI runs them on Linux, macOS, and Windows, on Python 3.11 and free-threaded 3.15t; cold-cache tests run where passwordless cache dropping works (all three CI runners do). Windows has no per-file residency query, so there the cache tests check that the purge runs, not what it evicted, and runs record `inputs_resident` as null.

## Open questions

1. **Linux counters on `ref-linux`.** They are implemented and unit-tested, but they're measured end to end only once the machine exists (#6). GitHub's Linux runners usually lack a usable PMU.
2. **Process-tree counters on macOS** cover only the root process. Scenarios should `exec` the measured program directly, not through a shell or launcher.

## Differences from PLAN.md and M0-TASKS.md

| Document says | Harness does | Why |
| :--- | :--- | :--- |
| Hardware counters "from macOS kperf" | macOS reads the kernel's per-task cycle and instruction counters through `proc_pid_rusage` (RUSAGE_INFO_V6) | The counters come from the same PMU as kperf's, but need no root and no private framework, and are exact per process. kperf would need root for every run |
| "peak RSS excluding clean file-backed pages" (M0-TASKS.md; PLAN.md until this change) | Excludes all file-backed pages, clean and dirty; PLAN.md now says so | Neither OS exposes a cheap per-process count of dirty file-backed pages: Linux would need `smaps_rollup`, which walks page tables under the mmap lock and perturbs large processes. Excluding all of them makes the two OSes measure the same thing, and dirty file pages can be written back, so they are reclaimable like clean ones |
| "`bench/` runs a sample scenario on both machines" | Runs and records on `ref-mac`; `ref-linux` is deferred (#6) | Hardware is deferred until there's a working database (machines.md) |
