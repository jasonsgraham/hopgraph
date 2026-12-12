# Benchmarks

The benchmark harness, scenarios, dataset scripts, and results history. It is built in M0:

| Part | Task |
| :--- | :--- |
| Machines ([`machines.md`](machines.md), `machines/machine`) | M0-06 [#6](https://github.com/jasonsgraham/hopgraph/issues/6) |
| Dataset scripts ([`datasets/`](datasets/README.md)) | M0-07 [#7](https://github.com/jasonsgraham/hopgraph/issues/7) |
| Harness core | M0-15 [#13](https://github.com/jasonsgraham/hopgraph/issues/13) |
| CI performance-regression gate | M0-18 [#36](https://github.com/jasonsgraham/hopgraph/issues/36) |
| Baselines | M0-30 to M0-34 |

## Contract with CI

The nightly workflow (`.github/workflows/bench.yml`) runs `bench/run --suite nightly` on the reference machine once that machine is registered as a self-hosted runner with the label `hopgraph-reference` and the repository variable `BENCH_RUNNER_READY` is set to `true`. M0-15 provides the `bench/run` entry point.

## Data

Downloaded datasets live in `$HOPGRAPH_DATA` (default `bench/data/`) and raw run output in `bench/results/raw/`. Neither is committed; `bench/datasets/fetch` reproduces the data from pinned sources and checksums.
