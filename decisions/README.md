# Decision records

One record per decision that would be expensive to change later. Copy [0000-template.md](0000-template.md) to `NNNN-short-title.md` using the next free number. Every number in a record cites the harness run that produced it. ARCH signs off before a record is marked `accepted`, and the record lists the doc changes it requires.

## M0 decisions

All ten are recorded under M0-41 ([#31](https://github.com/jasonsgraham/hopgraph/issues/31)).

| Decision | Evidence | Owner | Record |
| :--- | :--- | :--- | :--- |
| Cypher parser | M0-21 [#17](https://github.com/jasonsgraham/hopgraph/issues/17) | QRY | [0002: hand-written recursive descent](0002-cypher-parser.md) |
| Morsel scheduler | M0-22 [#18](https://github.com/jasonsgraham/hopgraph/issues/18) | QRY | [0003: custom work-stealing pool](0003-morsel-scheduler.md) |
| Factorized vector representation | M0-37 [#29](https://github.com/jasonsgraham/hopgraph/issues/29) | QRY | [0004: group tree with implicit and explicit runs](0004-factorized-representation.md) |
| HTTP stack | M0-24 [#20](https://github.com/jasonsgraham/hopgraph/issues/20) | INFRA | [0005: hyper 1 + hyper-util](0005-http-stack.md) |
| Remote I/O client | M0-25 [#21](https://github.com/jasonsgraham/hopgraph/issues/21) | INFRA | [0006: object_store](0006-remote-io-client.md) |
| Graph renderer | M0-23 [#19](https://github.com/jasonsgraham/hopgraph/issues/19) | FE | [0007: cosmos.gl](0007-graph-renderer.md) |
| `io_mode` default | M0-36 [#28](https://github.com/jasonsgraham/hopgraph/issues/28) | STOR | [0008: `mmap` with access hints](0008-io-mode.md) |
| `topology_encoding` default and decoded-cache policy | M0-35 [#27](https://github.com/jasonsgraham/hopgraph/issues/27) | STOR | [0009: `fixed`; decoded cache `auto`](0009-topology-encoding.md) |
| `reorder` default | M0-35 [#27](https://github.com/jasonsgraham/hopgraph/issues/27) | STOR | [0010: `none`](0010-reorder.md) |
| License | M0-05 [#5](https://github.com/jasonsgraham/hopgraph/issues/5) | ARCH | [0001: Apache-2.0](0001-license.md) |
