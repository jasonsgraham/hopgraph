# 0009: `topology_encoding` default and decoded-cache policy

- **Status**: accepted
- **Date**: 2026-12-21
- **Owner**: STOR; sign-off: ARCH (Jason Graham)
- **Issue**: #31 (M0-41); evidence from #27 (M0-35)

## Context

Static topology partitions store neighbor lists either fixed-width or compressed: delta-encoded and bit-packed in blocks of 128 with a per-partition fixed-width fallback (architecture §1.1). The provisional default was `compressed`. Iterative algorithms can decode a compressed partition once into the **decoded cache** (§4.5). The ingest option `topology_encoding` and the setting `decoded_cache` expose both. The encoding is written into every bundle, so its default is expensive to change after M1.

## Options

| Option | Summary | Pros | Cons |
| :--- | :--- | :--- | :--- |
| `fixed` | 4- or 8-byte IDs, GAPBS `.sg` layout | No decode cost; matches the baseline it is measured against | 28–40% larger |
| `compressed` (the study's `packed`) | Blocked delta + bit-packing | Smaller; the only encoding with margin under the Twitter-2010 size target | 1.3–1.8× on scans and 2.8–3.9× on BFS in memory |
| Per-partition choice by size | Compress only partitions near `memory_limit` | Adapts | A second decision rule at ingest; the out-of-memory case is close to a tie anyway |

## Measurements

[`bench/studies/topology-layout.md`](../bench/studies/topology-layout.md): `ref-mac` (M2, 8 threads, 16 GB), commit `efc7926`, suite `topology-study` in `bench/results/history/ref-mac.jsonl`; median seconds, input order.

| Workload | fixed | compressed | compressed + decoded cache | Harness runs (fixed; compressed; cached) |
| :--- | ---: | ---: | ---: | :--- |
| PageRank, LiveJournal, warm | **0.837** | 1.286 | 0.982 (0.169 decode) | `20261213T231817Z-csr-pagerank-soc-LiveJournal1-none-fixed-warm`; `20261213T231837Z-csr-pagerank-soc-LiveJournal1-none-packed-warm`; `20261213T231827Z-csr-pagerank-soc-LiveJournal1-none-packed-cached-warm` |
| BFS, LiveJournal, warm | **0.042** | 0.123 | — | `20261213T230735Z-csr-bfs-soc-LiveJournal1-none-fixed-warm`; `20261213T230739Z-csr-bfs-soc-LiveJournal1-none-packed-warm` |
| BFS, Orkut, warm | **0.036** | 0.141 | — | `20261213T230450Z-csr-bfs-com-Orkut-none-fixed-warm`; `20261213T230529Z-csr-bfs-com-Orkut-none-packed-warm` |
| WCC, Orkut, warm | **0.180** | 0.326 | — | `20261214T005201Z-csr-wcc-com-Orkut-none-fixed-warm`; `20261214T005207Z-csr-wcc-com-Orkut-none-packed-warm` |
| PageRank, Twitter-2010 (larger than memory), cold | **38.6** | 44.3 | 41.9 (10.0 decode) | `20261213T233546Z-csr-pagerank-twitter-2010-none-fixed-cold`; `20261213T234001Z-csr-pagerank-twitter-2010-none-packed-cold`; `20261213T233750Z-csr-pagerank-twitter-2010-none-packed-cached-cold` |
| Triangle count, Twitter-2010, cold (one repetition) | 418.8 | **284.3** | — | `20261214T003836Z-csr-tc-twitter-2010-none-fixed-cold`; `20261214T004539Z-csr-tc-twitter-2010-none-packed-cold` |
| Topology size, Twitter-2010 | 11.56 GiB | **7.34 GiB** | — | study table "Bundle sizes" |

## Decision

- **`topology_encoding` default: `fixed`.** In memory, compression costs 1.3–3.9× on PageRank, BFS, and WCC for a 28–40% size saving, and fixed is GAPBS's layout, the reference the kernels are measured against (PLAN: within 1.5× of GAPBS).
- **`compressed` stays as the option** for graphs whose topology approaches `memory_limit`. There it costs 0.94–1.26× of fixed and once ran faster, and it is the only encoding with margin under PLAN's Twitter-2010 size target. The per-partition fixed-width fallback stays part of it.
- **Decoded cache (`decoded_cache = auto`)**: on for iterative algorithms over compressed partitions when the decoded size fits within `memory_limit`; never for single traversals. It brings PageRank to 1.14–1.19× of fixed, decode included. On LiveJournal, decoding one partition (0.17 s) costs four times a whole BFS (0.04 s), so traversals read the compressed form directly.

## Consequences and doc changes

- [x] architecture.md §1.1 (neighbor encoding and the topology specs table), §2.1 spec-level options, §4.5: `fixed` is the default
- [x] `specs/ingest-spec.md` and `specs/ingest-spec.schema.json`: `topology_encoding` default `fixed`
- [x] `specs/settings.md`: `decoded_cache` default decided
- [x] PLAN.md M0 decisions table and M1 scope: link this record
- [x] M0-40: `.nbr` layouts for both encodings ([specs/bundle-format.md](../specs/bundle-format.md#binary-files), #30)
- [ ] PLAN: state the Twitter-2010 topology target in GiB or GB (study finding 9; M0-42)
- [ ] Measure `compressed` again if its blocks get narrower (patched frame-of-reference, a separate width for list-start entries, or per-node blocks above a degree threshold)
