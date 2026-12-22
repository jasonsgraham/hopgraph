# 0010: `reorder` default

- **Status**: accepted
- **Date**: 2026-12-21
- **Owner**: STOR; sign-off: ARCH (Jason Graham)
- **Issue**: #31 (M0-41); evidence from #27 (M0-35)

## Context

Physical IDs are internal, so ingest can renumber the nodes of a namespace for cache locality (architecture §1.2, §4.5). Renumbering disables the identity mapping of the dense-integer fast path and persists a `logical_of` array, and it is unavailable when an attached node file pins positions. The ingest option `reorder` takes `none`, `degree`, or `bfs`; the default was provisional.

## Options

| Option | Summary | Pros | Cons |
| :--- | :--- | :--- | :--- |
| `none` | Input order | No permutation pass; keeps the dense-integer identity mapping | Relies on the input's own locality |
| `degree` | Hubs first | Narrows compressed blocks by up to 1.1 bits | Puts the heaviest work in the first morsels |
| `bfs` | BFS discovery order | Locality for traversals | Gains small and inconsistent |

## Measurements

[`bench/studies/topology-layout.md`](../bench/studies/topology-layout.md): `ref-mac` (M2, 8 threads), commit `efc7926`, suite `topology-study` in `bench/results/history/ref-mac.jsonl`. Time relative to input order, fixed encoding; the scheduler split work by node count.

| Workload | degree | bfs | Harness runs (none; degree; bfs) |
| :--- | ---: | ---: | :--- |
| PageRank, LiveJournal | 1.24 | 0.97 | `20261213T231817Z-csr-pagerank-soc-LiveJournal1-none-fixed-warm`; `20261213T231742Z-csr-pagerank-soc-LiveJournal1-degree-fixed-warm`; bfs in the study table |
| PageRank, Orkut | 1.03 | **0.82** | `20261213T231604Z-csr-pagerank-com-Orkut-none-fixed-warm`; `20261213T231423Z-csr-pagerank-com-Orkut-degree-fixed-warm`; bfs in the study table |
| PageRank, Twitter-2010, cold | 1.35 | 1.11 | `20261213T233546Z-csr-pagerank-twitter-2010-none-fixed-cold`; `20261213T232625Z-csr-pagerank-twitter-2010-degree-fixed-cold`; `20261213T231849Z-csr-pagerank-twitter-2010-bfs-fixed-cold` |
| BFS, Orkut | 1.17 | 1.16 | `20261213T230450Z-csr-bfs-com-Orkut-none-fixed-warm`; `20261213T230440Z-csr-bfs-com-Orkut-degree-fixed-warm`; bfs in the study table |
| Triangle count, Twitter-2010, cold | **2.54** | 0.76 (one repetition) | `20261214T003836Z-csr-tc-twitter-2010-none-fixed-cold`; `20261214T000307Z-csr-tc-twitter-2010-degree-fixed-cold`; `20261213T235202Z-csr-tc-twitter-2010-bfs-fixed-cold` |

Degree order kept 1.5 of 8 cores busy on Twitter-2010's triangle count, against 4.7 in input order.

## Decision

**`reorder` default: `none`.** Degree order is slower almost everywhere (up to 2.5× fixed and 3.6× compressed), because it puts the hubs in the first morsels. BFS order gains at most 18% (Orkut PageRank), is mixed elsewhere, and doesn't help compression. The datasets' input orders likely already have crawl locality. `degree` and `bfs` stay available as options.

## Consequences and doc changes

- [x] architecture.md §2.1 spec-level options: default `none`
- [x] `specs/ingest-spec.md`: `reorder` default decided
- [x] PLAN.md M0 decisions table: links this record
- [ ] Measure degree order again once the M3 scheduler with degree-aware splitting (decision 0003) exists; finding 5 of the study is a scheduling result as much as an ordering one
