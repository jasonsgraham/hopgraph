# Spike: morsel scheduler (M0-22)

[#18](https://github.com/jasonsgraham/hopgraph/issues/18). This spike asks whether HopGraph's morsel scheduler should be custom work stealing or an existing pool (PLAN M0, decision "Morsel scheduler"; architecture §3.3). The criteria are degree-aware splitting on Twitter-2010's supernodes, per-core utilization, and cancellation latency. It also measures what the issue doesn't list but the server and UI depend on: a short query's latency while a long one runs. It feeds M0-41. Per [spikes/README.md](../README.md), none of this code is carried into `crates/` unless a decision record says so.

## Candidates

| Scheduler | Code | How |
| :--- | :--- | :--- |
| **static** | [`sched.rs`](src/sched.rs) | One thread per core, spawned per job. Each thread gets an equal share of the job's weight up front, in whole items, and works through it in morsels. No stealing: the baseline for what stealing is worth |
| **rayon-nodes** | [`sched.rs`](src/sched.rs) | rayon 1.12 over morsels of 2,048 nodes, whatever their degree, as the M0-20 kernels do |
| **rayon-split** | [`sched.rs`](src/sched.rs), [`task.rs`](src/task.rs) | rayon over morsels cut up front by weight, where a list over the budget is split into parts: degree-aware splitting on an existing pool |
| **custom** | [`pool.rs`](src/pool.rs), [`deque.rs`](src/deque.rs), [`task.rs`](src/task.rs) | A fixed set of workers shared by all jobs. Each job has its own Chase-Lev deque per worker (written for the spike, with no unsafe code) plus a shared queue. A worker halves the task it takes by weight until it fits the budget, keeps one half, and pushes the other, so thieves take the largest pieces and a supernode is split only when it runs. Jobs have priorities, and workers choose a job again after every morsel |

**Shared by all four**:
- **Morsel weight** ([`task.rs`](src/task.rs)): list entries plus 32 per item. The default budget is 65,536, which is 2,048 items with empty lists (the morsel of architecture §3.3), or 65,504 entries of one list.
- **Cancellation**: every scheduler checks a flag before each morsel.
- **Measurement**: a meter records each worker's time inside kernels and the end of its last morsel.

## Kernels and data

| Kernel | Data | Skew |
| :--- | :--- | :--- |
| **PageRank** gather: one pull iteration's sums over in-neighbors. A split node's parts add atomically | Twitter-2010 `in` partition: 41.7 million nodes, 1.47 billion entries | The largest in-list has 770,155 entries, and 84 lists are over the budget. High-degree IDs cluster, so the heaviest 2,048-node morsel holds 43.9 million entries, 608 times the average |
| **Two-hop** from the node with the most `out` entries: every entry of every list in its frontier | Twitter-2010 `out` | A 3.0-million-node frontier with 283 million entries in total. Its largest list has 2.7 million entries |
| **Triangle count**, degree-ordered | com-Orkut `both`, oriented: 117 million entries | Lists are short (at most 535 entries), but the cost per entry is an intersection, so weight is only a proxy for time |
| **No-op**: morsels that do nothing | 100 million items | Scheduling overhead only |

All four schedulers give identical results: 627,584,181 triangles (SNAP's count), the same two-hop entry count and ID sum, and PageRank sums equal to 13 digits.

## Method

- **Machines**:
  - **ref-mac**: M2, 4 performance and 4 efficiency cores, 16 GB, macOS 26.7, Rust 1.100.1, 8 workers.
  - **pop-os**: i5-3210M, 2 cores with 2 hyper-threads each, 15 GB, Linux: a cross-check of PageRank, cancellation, and concurrency, with 4 workers.
  - Builds are in the page cache. Thread pinning isn't tested: macOS has no affinity API.
- **Single job** (`run`):
  - Wall time, utilization (busy time over workers × wall time), the least-busy worker, and the **tail**: from the first worker running out of work to the end of the job.
  - Two-hop and triangle count: medians of 5 and 3 runs after a warm-up.
  - PageRank: the median of 9, interleaved across schedulers ([`results/pagerank-interleaved.jsonl`](results/pagerank-interleaved.jsonl)). Run back to back, PageRank times varied by up to 3× with the order of the runs.
- **Cancellation** (`cancel`): a second thread sets the flag at a random point between 10% and 90% of the job's uncancelled time. Latency runs from setting the flag to the job's return: 30 trials (15 for triangle count).
- **Concurrent** (`concurrent`): one thread runs PageRank iterations (gather, then apply) on the pool without pause. Every 50 ms another submits a two-hop query from a random node with 10 to 1,000 followers, at a higher priority where the scheduler has priorities. Results compare latency with and without the PageRank load, plus PageRank's own rate.
  - **static** spawns threads per job, so the two jobs share the cores through the OS.
  - **rayon-split, separate pools** runs the short queries in a second rayon pool of 8 threads.
- **Overhead** (`run --kernel noop`): wall time at budgets of 65,536 and 512 (16 items), median of 5.
- **Raw results**: [`results/`](results/). [`measure`](measure) reruns everything on ref-mac.

## Results

### Single jobs (ref-mac)

| Kernel | Scheduler | Wall | Utilization | Least-busy worker | Tail (median) | Tail (max) |
| :--- | :--- | ---: | ---: | ---: | ---: | ---: |
| PageRank | static | 2.55 s | 73% | 56% | 1,074 ms | 3,345 ms |
| | rayon-nodes | 3.36 s | 64% | 59% | 1,155 ms | 4,160 ms |
| | rayon-split | 1.54 s | 95% | 95% | 5.6 ms | 38 ms |
| | **custom** | **1.52 s** | **99%** | **98%** | **0.3 ms** | **2 ms** |
| Two-hop | static | 48 ms | 72% | 35% | 30.8 ms | 35 ms |
| | rayon-nodes | 46 ms | 92% | 81% | 2.6 ms | 10 ms |
| | rayon-split | 52 ms | 90% | 83% | 0.3 ms | 25 ms |
| | **custom** | **44 ms** | **95%** | **87%** | **0.1 ms** | **0.4 ms** |
| Triangle count | static | 14.13 s | 67% | 43% | 8,229 ms | 8,262 ms |
| | rayon-nodes | 10.87 s | 96% | 95% | 555 ms | 621 ms |
| | rayon-split | 10.47 s | 100% | 100% | 33 ms | 618 ms |
| | **custom** | **10.23 s** | **100%** | **100%** | **15 ms** | **37 ms** |

On pop-os, PageRank (median of 6) takes 6.84 s with static, 6.23 s with rayon-nodes, 6.01 s with rayon-split, and 6.04 s with custom. The tails are 1,117 ms, 10.6 ms, 24 ms, and 0.2 ms.

### Cancellation latency

From setting the flag to the job's return: p50 / p90 / max.

| Kernel (machine) | static | rayon-nodes | rayon-split | custom |
| :--- | ---: | ---: | ---: | ---: |
| PageRank (ref-mac) | 0.3 / 3.1 / 10 ms | 4.8 / 55 / **73 ms** | 0.8 / 7.2 / 10 ms | 0.4 / 6.3 / 10 ms |
| PageRank (pop-os) | 0.5 / 1.1 / 1.4 ms | 13 / 64 / **166 ms** | 0.5 / 0.9 / 1.1 ms | 0.3 / 1.1 / 1.5 ms |
| Two-hop (ref-mac) | 0.08 / 0.10 / 0.14 ms | 1.7 / 6.6 / 12 ms | 0.13 / 0.19 / 0.36 ms | 0.08 / 0.10 / 0.10 ms |
| Triangle count (ref-mac) | 36 / 59 / 62 ms | 191 / 325 / **368 ms** | 40 / 56 / 64 ms | 30 / 48 / 54 ms |

PLAN's target is that every long-running query cancels within 100 ms.

### A short query next to PageRank

Two-hop latency, in ms, p50 / p99 / max, on ref-mac (8 workers). pop-os results (4 workers, 30 s) are in brackets.

| Scheduler | Short query alone | Short query under PageRank | Short queries completed | PageRank iterations/s, alone → loaded |
| :--- | ---: | ---: | ---: | ---: |
| static (threads per job) | 1.5 / 12 | 0.65 / 19 / 33 [1.9 / 6 / 28] | 347 [574] | 0.216 → 0.217 |
| rayon-nodes, one pool | 0.8 / 10 | 0.36 / **3,083 / 4,316** [5,357 / 6,178 / 6,178] | 131 [9] | 0.199 → 0.185 |
| rayon-split, one pool | 0.8 / 14 | 66 / **3,721 / 3,721** [164 / 5,954 / 5,954] | 25 [14] | 0.299 → 0.288 |
| rayon-split, a pool per query class | 0.6 / 8 | 0.35 / 12 / 25 [1.3 / 12 / 50] | 355 [571] | 0.285 → 0.307 |
| **custom, priority** | 1.0 / 13 | **0.39 / 11 / 24** [0.23 / 2.4 / 27] | 358 [593] | 0.293 → 0.332 |

A short query runs faster with PageRank going than alone (p50) because the cores are already at full clock.

### Overhead and cost

| | static | rayon-nodes | rayon-split | custom |
| :--- | ---: | ---: | ---: | ---: |
| Cost per morsel per worker (budget 512: 6.3 to 8.4 million morsels) | 116 ns | 74 ns (2,048 nodes, fixed) | 66 ns, plus a 72 ns serial cut per morsel | 92 ns |
| No-op job of 100 million items at the default budget | 0.79 ms | 0.43 ms | 4.0 ms (3.5 ms cutting) | 0.89 ms |
| Cutting before the first morsel runs, PageRank | none | none | 69 ms (4.5% of the job) | none |
| Code (non-blank, non-comment lines) | about 30 | about 15 | about 15, plus 151 for splitting | 353 (pool 273, deque 80), plus 151 for splitting |
| Dependencies | none | 6 crates (rayon, rayon-core, crossbeam-deque, -epoch, -utils, either) | 6 crates | none |
| Unsafe code | none | inside rayon | inside rayon | 3 blocks, all to lend the caller's kernel to the workers (rayon does the same internally) |

## Findings

1. **Degree-aware splitting decides single-job performance, not the choice of pool.**
   - **PageRank**: rayon-nodes takes 3.36 s, and either splitting scheduler takes about 1.53 s.
   - **The cause**: the heaviest 2,048-node morsel holds 43.9 million entries. One worker spends about a second on it, while the others go idle (tail 1,155 ms, utilization 64%).
   - **With splitting**: on rayon or the custom pool, utilization is 95–100% and the tail is milliseconds, on every kernel.
   - **Two-hop**: the gap is small at 46 vs. 44 ms. Its frontier is in random order, so heavy lists don't share a morsel.
2. **Stealing matters on asymmetric cores.**
   - **ref-mac**: static partitioning by equal weight loses 38% on triangle count (14.1 vs. 10.2 s, an 8.2 s tail) and 68% on PageRank. Efficiency cores, and triangle cost that weight doesn't predict, leave fast threads idle.
   - **pop-os** (symmetric cores with hyper-threads): static is still 13% slower on PageRank.
3. **Weight-bounded morsels keep cancellation within PLAN's 100 ms; node morsels don't.**
   - **Node morsels**: rayon-nodes misses the target on triangle count (368 ms max) and on PageRank on pop-os (166 ms).
   - **Weight-bounded morsels**: every other scheduler stops within about 10 ms on PageRank and 0.4 ms on two-hop.
   - **Triangle count is the exception**: weight-bounded schedulers still take up to 54–64 ms, because a budget counted in entries doesn't bound time when the cost per entry varies (an intersection per entry). The target holds with only a 1.6× margin. Kernels like it need a cost estimate in their weight (for triangles, the lengths of the two intersected lists) or a cancellation check inside the morsel.
4. **A shared rayon pool can't serve a short query while a long one runs. This is the deciding difference between the pools.**
   - **Shared pool**: a short query's p99 rises from 10–14 ms to 3.1–3.7 s on ref-mac and 5.4–6.0 s on pop-os. rayon-split completed 25 short queries in 20 s, against 358 for the custom pool.
   - **Why**: a job submitted to a busy rayon pool from outside waits until the workers have no local work and nothing left to steal. In practice that is the end of the PageRank pass.
   - **Custom pool**: workers move to the higher-priority job at their next morsel boundary. The short query stays at its idle latency (p99 11 ms, 2.4 ms on pop-os), and PageRank's rate doesn't drop.
   - **A second rayon pool per query class** matches it (p99 12 ms), but only by running 16 threads on 8 cores and leaving the arbitration to the OS. There are no priorities, no control over shares, and the thread count grows with every class of concurrent work: interactive queries, the web UI, algorithms, and ingest (the `threads` setting covers all of them, architecture §6.5).
5. **Overhead doesn't decide this.**
   - **Per morsel**: every scheduler costs 66–116 ns per morsel per worker. At the default budget that is under a millisecond for a 100-million-item job.
   - **Cutting up front costs a serial pass**: splitting a list only when it runs avoids that pass. Cutting up front costs 69 ms per PageRank job on rayon-split, and 451 ms before the first morsel for 6.25 million small morsels.
6. **The custom pool is small, but it is concurrent code that the project must own.**
   - **Size**: 353 lines, plus the 151-line splitting module that rayon-split needs too. No dependencies.
   - **Unsafe code**: three blocks, all for lending a borrowed kernel to the workers. The deque stores tasks in atomic slots, so it has no unsafe code.
   - **Verification so far**: a stress test (200,000 tasks, 3 thieves), coverage tests that check every scheduler and budget runs each list entry exactly once, and result equality across schedulers on three kernels.
   - **Not checked**: the deque and the sleep protocol haven't been through a model checker such as loom.

## Recommendation for M0-41

| Decision | Recommendation | Evidence |
| :--- | :--- | :--- |
| Morsel scheduler | **Custom work-stealing pool**: one fixed set of workers for queries, algorithms, and ingest. Each job has per-worker deques, and workers choose a job again by priority at every morsel boundary | Only a pool that knows about jobs keeps a short query at its idle latency next to a long one (finding 4). It matches or beats rayon with splitting on every single-job measure (findings 1–3, 5), at 353 lines and no dependencies (finding 6) |
| Degree-aware splitting | **Split as work is taken**: halve the taken task by weight (entries plus a per-item cost) until it fits the budget, splitting single lists into parts. Make it part of the scheduler, not of each kernel | Finding 1: it turns PageRank's 1.2 s tail into milliseconds. Unlike cutting up front, it needs no serial pass (finding 5) |
| Morsel budget | **Weight, not node count**: 2,048 items or about 65,000 entries. Kernels whose cost per entry varies supply a cost estimate in the weight | Finding 3: node morsels miss the 100 ms cancellation target, and an entry budget alone leaves triangle count with a 1.6× margin |
| Cancellation | **A flag checked before every morsel**. Tasks of a cancelled job are dropped unrun | Every weight-bounded scheduler stops within about 10 ms on PageRank and two-hop (finding 3) |
| Before M3 | **Model-check the deque and the sleep protocol with loom**. Keep the coverage and stress tests in CI. Measure fairness among more than two concurrent jobs, and how progress reporting interacts with the meter | Finding 6 |

## Use

```console
$ cargo test --release      # deque, splitting, coverage, cancellation, priority, equal results
$ B=target/release/scheduler-spike D=$HOPGRAPH_DATA/csr
$ $B info --graph $D/twitter-2010/none --part in
$ $B run --kernel pagerank --graph $D/twitter-2010/none --sched custom --reps 3
$ $B run --kernel twohop --graph $D/twitter-2010/none --part out --rank 0 --sched rayon-split --budget 16384
$ $B cancel --kernel tc --graph $D/com-Orkut/none --sched rayon-nodes --trials 15
$ $B concurrent --graph $D/twitter-2010/none --sched rayon-split --short-pool separate
$ ./measure $HOPGRAPH_DATA > results/ref-mac.jsonl     # everything, about 25 minutes
```
