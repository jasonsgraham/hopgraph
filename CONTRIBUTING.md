# Contributing to HopGraph

HopGraph is in milestone M1 (Ingest and Topology). Start from the [M1 tracking issue](https://github.com/jasonsgraham/hopgraph/issues/101) and the task list in [M1-TASKS.md](M1-TASKS.md). M0 (Foundations) is accepted ([report](bench/acceptance/M0.md)); its task list is [M0-TASKS.md](M0-TASKS.md).

## Repository layout

| Path | Contents | Owner role |
| :--- | :--- | :--- |
| `crates/` | The Rust workspace crates of architecture §10 (see [crates/README.md](crates/README.md)) | ARCH |
| `python/` | The `hopgraph` Python package | PY |
| `web/` | The TypeScript web explorer | FE |
| `specs/` | Reference specifications written in M0 | ARCH |
| `decisions/` | One decision record per decision that is expensive to change | ARCH |
| `bench/` | Benchmark harness, scenarios, dataset scripts, results history | PERF |
| `corpus/` | Messy-input fixtures and their expected outcomes | ING |
| `spikes/` | Throwaway prototypes that answer an M0 question | Per spike |

## Rules

- **Spikes stay in `spikes/`.** They are excluded from the Cargo workspace and are never a dependency of anything in `crates/`. Production code is written fresh; it reuses spike code only where a decision record says so.
- **Decisions are recorded.** Copy [decisions/0000-template.md](decisions/0000-template.md), cite the harness run behind every number, and list the doc changes the decision requires. ARCH signs off.
- **Baselines are never linked into HopGraph.** External systems used for comparison (some GPL-licensed) run as separate processes from the harness.
- **Docs move with the code.** A change that diverges from [architecture.md](architecture.md) updates the doc in the same pull request.
- **Performance claims come from the harness.** Numbers in docs, issues, and pull requests cite a harness run, not an ad-hoc measurement.
- **Python follows [specs/python-runtime.md](specs/python-runtime.md).** Code runs on 3.11 and on free-threaded 3.14t+, never relies on the GIL, declares `__lazy_modules__`, and passes `encoding=` for text I/O. `python .github/scripts/check-python` checks it (CI runs it).

## Toolchain

The Rust toolchain is pinned in [rust-toolchain.toml](rust-toolchain.toml), and `rustup` installs it automatically. Make sure `cargo` resolves to rustup's proxy (`~/.cargo/bin/cargo`), not a system or Homebrew `cargo`, which ignores the pin.

Before pushing, run the same checks as CI:

```console
$ cargo fmt --all --check
$ cargo clippy --workspace --all-targets --locked -- -D warnings
$ cargo test --workspace --locked
$ cargo doc --workspace --no-deps --locked
```

## Continuous integration

- **CI** (`.github/workflows/ci.yml`): formatting, crate layering (`.github/scripts/check-layering`), the Python runtime standard (`.github/scripts/check-python`), clippy, and docs on Linux; build and test on Linux, macOS, and Windows, each on x86-64 and arm64; a Linux job that runs the tests under a 16 GB memory cap with swap disabled, after proving that a 17 GB allocation is stopped; on all six platforms, the Python wheel is built once and installed and tested on Python 3.11, the latest Python, and free-threaded 3.14t and 3.15t with the GIL left disabled; the web bundle is built and checked against its 2 MB compressed budget; on Linux and macOS, the benchmark tools are tested on Python 3.11 and free-threaded 3.15t (dataset fetch tests, the dataset manifest, the harness tests including cold-cache runs, the targets/PLAN.md sync, the machine fingerprint and hygiene check, and a Python 3.11 compile of every Python file); the spikes (`spikes/csr`, `spikes/factorized`, `spikes/http`, `spikes/parser`, `spikes/remote`, `spikes/scheduler`) are formatted, linted, and tested on Linux x86-64 and macOS arm64, and the renderer spike (`spikes/renderer`) is type-checked and built on Linux; and every messy-input corpus fixture is checked against its expected-outcome schema, the ingest spec schema, and the corpus coverage list (`corpus/check`), and its remote fixtures are read back through the local HTTP and S3 test servers on Linux and macOS (`corpus/serve --check`).
- **Benchmarks** (`.github/workflows/bench.yml`): a nightly hook for the reference machine. It stays skipped until the machine is registered as a self-hosted runner and the repository variable `BENCH_RUNNER_READY` is `true` (M0-06, M0-15, M0-18).

## Workflow

1. Pick an issue whose **blocked by** list is clear, and assign yourself.
2. Work on a branch; open a pull request that says `Closes #N`.
3. CI must be green to merge.

## License

HopGraph is licensed under [Apache-2.0](LICENSE) ([decision record 0001](decisions/0001-license.md)). Under Section 5 of the license, contributions you submit are licensed under the same terms; no separate contributor agreement is needed. Third-party dependencies must use Apache-2.0-compatible licenses (MIT, BSD, ISC, Zlib, Apache-2.0, and similar).
