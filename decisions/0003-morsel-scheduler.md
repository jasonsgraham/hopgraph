# 0003: Morsel scheduler

- **Status**: accepted
- **Date**: 2026-12-21
- **Owner**: QRY; sign-off: ARCH (Jason Graham)
- **Issue**: #31 (M0-41); evidence from #18 (M0-22)

## Context

Queries, algorithms, and ingest all run as morsels on one set of worker threads (architecture §3.3, the `threads` setting in §6.5). The scheduler decides how supernodes are spread across cores, how fast a cancelled job stops (PLAN: within 100 ms), and whether a short query stays fast while a long algorithm runs, as it must when the explorer and a notebook share an engine (§7.1). PLAN's criterion: control over degree-aware splitting and cancellation.

## Options

| Option | Summary | Pros | Cons |
| :--- | :--- | :--- | :--- |
| static | Threads per job, equal-weight ranges | Trivial | No stealing: loses 38–68% on asymmetric cores |
| rayon, node morsels | `par_iter` over 2,048-node chunks | No code to own | A supernode stalls one worker; misses the cancellation target |
| rayon, split morsels | rayon plus up-front cutting by weight | Fast single jobs | A short query waits behind a long job in a shared pool (p99 3–6 s) |
| **custom pool** | Per-job, per-worker deques; workers choose a job by priority at each morsel boundary; lazy weight-based splitting | Fastest single jobs; short-query latency unchanged under load | 353 lines of concurrent code the project owns |

## Measurements

[`spikes/scheduler`](../spikes/scheduler/README.md), spike measurements on `ref-mac` (M2, 8 workers) with a cross-check on `pop-os` (i5-3210M, 4 workers), commit `b3788c4`. Raw results: `spikes/scheduler/results/ref-mac.jsonl`, `pop-os.jsonl`, and `pagerank-interleaved.jsonl`.

| Metric | static | rayon-nodes | rayon-split | custom |
| :--- | ---: | ---: | ---: | ---: |
| PageRank gather pass, Twitter-2010 `in` (ref-mac) | 2.55 s | 3.36 s | 1.54 s | **1.52 s** |
| PageRank tail, median | 1,074 ms | 1,155 ms | 5.6 ms | **0.3 ms** |
| Triangle count, com-Orkut | 14.13 s | 10.87 s | 10.47 s | **10.23 s** |
| Cancellation, triangle count, max | 62 ms | **368 ms** | 64 ms | 54 ms |
| Cancellation, PageRank on pop-os, max | 1.4 ms | **166 ms** | 1.1 ms | 1.5 ms |
| Two-hop p99 while PageRank runs, one pool (ref-mac) | 19 ms | 3,083 ms | 3,721 ms | **11 ms** |
| Same, pop-os | 6 ms | 6,178 ms | 5,954 ms | **2.4 ms** |
| Cost per morsel per worker | 116 ns | 74 ns | 66 ns + 72 ns cut | 92 ns |

## Decision

**Custom work-stealing pool**, with these parts:

- **One pool** for queries, algorithms, and ingest, sized by `threads`. Each job has per-worker deques; at every morsel boundary a worker picks the highest-priority job with work.
- **Degree-aware splitting as work is taken**: a taken task is halved by weight (entries plus a per-item cost) until it fits the budget, splitting single neighbor lists into ranges. It is part of the scheduler, not of each kernel, and needs no serial pass before the first morsel.
- **Morsel budget by weight**: 2,048 items or about 65,000 entries, whichever is reached first. Kernels whose cost per entry varies (triangle count) put a cost estimate in the weight.
- **Cancellation**: a flag checked before every morsel; tasks of a cancelled job are dropped unrun.

The deciding measurement is the short query next to PageRank: only a pool that knows about jobs keeps it at its idle latency without a pool per query class, which runs 16 threads on 8 cores with no priorities.

## Consequences and doc changes

- [x] architecture.md §3.3A: the morsel is weight-bounded; splitting is lazy; one pool with priorities
- [x] CONCEPTS.md: the morsel definition
- [x] PLAN.md M0 decisions table: links this record
- [x] M1-05: the pool is `hopgraph-core::pool`, so ingest shares it; the spike's coverage, deque stress, cancellation, and priority tests run in CI with the crate's tests
- [ ] Before M3: model-check the deque and the sleep protocol with loom; measure fairness among more than two concurrent jobs, and progress reporting with the meter
