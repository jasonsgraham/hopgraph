# 0004: Factorized vector representation

- **Status**: accepted
- **Date**: 2026-12-21
- **Owner**: QRY; sign-off: ARCH (Jason Graham)
- **Issue**: #31 (M0-41); evidence from #29 (M0-37)

## Context

M3's operators pass factorized batches (architecture §3.7). The layout of a batch and the rules each operator follows on it are hard to change once every operator is written against them. PLAN's criterion: measured on 2-hop aggregates through Twitter-2010 supernodes.

## Options

| Option | Summary | Pros | Cons |
| :--- | :--- | :--- | :--- |
| Flat vectorized rows | One column per variable, prefix repeated per row | Simplest operators | Row counts explode: 283M rows for one 2-hop, trillions at 3 hops |
| **Group tree with implicit and explicit runs** | Each `Expand` adds a child group; a run is either a borrowed CSR slice (implicit) or a selection after a filter (explicit); rules R1–R7 say what each operator does on it | Counts and filters without enumerating rows; no copy of list data except filtered groups | Operators must handle groups; leaf-value aggregates gain little |

## Measurements

[`spikes/factorized`](../spikes/factorized/README.md); harness runs on `ref-mac` (M2, 8 threads), warm, 5 repetitions, commit `9205e37`, suite `factorized-study` in `bench/results/history/ref-mac.jsonl`.

| Query | Factorized | Flat | Harness runs |
| :--- | ---: | ---: | :--- |
| 2-hop `count(*)`, highest out-degree node, Twitter-2010 (283M rows) | **6.3 ms** | 125.0 ms | `20261214T140518Z-fz-count2-twitter-2010-factorized-warm`, `20261214T140925Z-fz-count2-twitter-2010-flat-warm` |
| Same with a filter on the middle node | **13.2 ms** | 125.3 ms | `20261214T141043Z-fz-filter2-twitter-2010-factorized-warm`, `20261214T141052Z-fz-filter2-twitter-2010-flat-warm` |
| 3-hop `count(*)` (2.5 × 10¹² rows) | **1.26 s** | ≈ 1,120 s (projected) | `20261214T141002Z-fz-count3-twitter-2010-factorized-warm` |
| `sum(c.followers)` over the 2-hop | 626 ms | 644 ms | `20261214T141304Z-fz-sum2-twitter-2010-factorized-warm`, `20261214T141317Z-fz-sum2-twitter-2010-flat-warm` |
| `count(DISTINCT c)` | 416 ms | 501 ms | `20261214T141020Z-fz-distinct2-twitter-2010-factorized-warm`, `20261214T141031Z-fz-distinct2-twitter-2010-flat-warm` |
| 3-hop count, 1,000 median-degree seeds on LiveJournal, p95 | **0.035 ms** | 0.230 ms | `20261214T141237Z-fz-seeds3-soc-LiveJournal1-factorized-warm`, `20261214T141241Z-fz-seeds3-soc-LiveJournal1-flat-warm` |

## Decision

**The group-tree layout with implicit and explicit runs, and rules R1–R7** as written in the spike README, as the representation M3's operators implement. Counting and filtering paths come first (R1, R3, R4), because that is where the measured gains are (9.5–1,000×). Leaf-value aggregates (`sum`, `count(DISTINCT)`, top-k) run within 3–21% of flat either way; making them fast is kernel work (vectorized gathers, partitioned counters), not a representation question. Small results pay nothing: the factorized p95 is lower than flat on median-degree seeds.

## Consequences and doc changes

- [x] architecture.md §3.7: names the layout, its runs, and the rule set
- [x] PLAN.md M0 decisions table: links this record
- [ ] M3: rule R5 and multi-hop relationship uniqueness are designed but not measured; measure them with the first operators
