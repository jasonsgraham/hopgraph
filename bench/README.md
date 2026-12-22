# Benchmarks

The benchmark harness, scenarios, dataset scripts, and results history. It is built in M0:

| Part | Task |
| :--- | :--- |
| Machines ([`machines.md`](machines.md), `machines/machine`) | M0-06 [#6](https://github.com/jasonsgraham/hopgraph/issues/6) |
| Dataset scripts ([`datasets/`](datasets/README.md)) | M0-07 [#7](https://github.com/jasonsgraham/hopgraph/issues/7) |
| Harness core ([`harness.md`](harness.md): `run`, `report`, [`scenarios/`](scenarios/), [`targets.toml`](targets.toml), `results/history/`) | M0-15 [#13](https://github.com/jasonsgraham/hopgraph/issues/13) |
| CI performance-regression gate | M0-18 [#36](https://github.com/jasonsgraham/hopgraph/issues/36) |
| Algorithm baselines: NetworKit, GAPBS, igraph ([`baselines/`](baselines/README.md)) | M0-31 [#23](https://github.com/jasonsgraham/hopgraph/issues/23) |
| Topology layout study ([`studies/topology-layout.md`](studies/topology-layout.md)) | M0-35 [#27](https://github.com/jasonsgraham/hopgraph/issues/27) |
| I/O mode study ([`studies/io-mode.md`](studies/io-mode.md)) | M0-36 [#28](https://github.com/jasonsgraham/hopgraph/issues/28) |
| Factorized representation study ([`spikes/factorized`](../spikes/factorized/README.md), scenarios `fz-*`) | M0-37 [#29](https://github.com/jasonsgraham/hopgraph/issues/29) |
| DuckDB and DuckPGQ baselines ([`baselines/`](baselines/README.md#duckdb-and-duckpgq-m0-30)) | M0-30 [#22](https://github.com/jasonsgraham/hopgraph/issues/22) |
| Neo4j GDS end-to-end baseline ([`baselines/`](baselines/README.md#neo4j-gds-community-edition-m0-32)) | M0-32 [#24](https://github.com/jasonsgraham/hopgraph/issues/24) |
| Kùzu and LadybugDB baselines ([`baselines/`](baselines/README.md#kùzu-0113-and-ladybugdb-m0-33)) and Cypher oracles ([`oracles/`](oracles/README.md)) | M0-33 [#25](https://github.com/jasonsgraham/hopgraph/issues/25) |
| PyG sampler baseline ([`baselines/`](baselines/README.md#pyg-neighborloader-m0-34)) | M0-34 [#26](https://github.com/jasonsgraham/hopgraph/issues/26) |
| M0 acceptance report ([`acceptance/M0.md`](acceptance/M0.md)) | M0-44 [#34](https://github.com/jasonsgraham/hopgraph/issues/34) |

## Contract with CI

The nightly workflow (`.github/workflows/bench.yml`) runs `bench/run --suite nightly` on the reference machine once that machine is registered as a self-hosted runner with the label `hopgraph-reference` and the repository variable `BENCH_RUNNER_READY` is set to `true`.

## Data

Downloaded datasets live in `$HOPGRAPH_DATA` (default `bench/data/`) and raw run output in `bench/results/raw/`. Neither is committed; `bench/datasets/fetch` reproduces the data from pinned sources and checksums. The results history, `bench/results/history/<machine>.jsonl`, is committed: decision records cite its run ids.
