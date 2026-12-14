# Study: I/O mode (M0-36)

[#28](https://github.com/jasonsgraham/hopgraph/issues/28). This study compares mmap with positioned reads (`pread`), with and without a block cache of the engine's own and with read-ahead requests, on three access patterns: random k-hop queries on Twitter-2010 on 16 GB, random feature-row fetch from ogbn-papers100M, and sequential scans (architecture §1.3). It is input to M0-41 for the `io_mode` default and whether `auto` ships.

**Scope: macOS only so far.** The task asks for all three OSes. Linux (O_DIRECT, `posix_fadvise`, and io_uring as the asynchronous path) and Windows need the machines in [#6](https://github.com/jasonsgraham/hopgraph/issues/6); the scenarios run there unchanged except for io_uring, which the spike does not have yet. The conclusions below are macOS conclusions.

## Method

- **Code**: the CSR spike ([`spikes/csr`](../../spikes/csr/README.md)), extended with the reader modes below, a k-hop kernel, and `rows` and `scan` workloads. All three workloads read through the same reader code.
- **Modes**:

  | Mode | How data is read | Cache |
  | :--- | :--- | :--- |
  | `mmap` | Page faults on a read-only mapping; `mmap-random` and `mmap-sequential` add `MADV_RANDOM` or `MADV_SEQUENTIAL` for the whole mapping | OS page cache |
  | `pread` | Positioned reads into per-thread buffers | OS page cache |
  | `buffered` | Positioned reads with `F_NOCACHE`, so the page cache is bypassed, into a fixed-size block cache: 8 GiB, sharded, CLOCK eviction, 16 KiB blocks (`buffered4k`: 4 KiB) | Its own; charged to the process |
  | `-prefetch` | Before reading a k-hop frontier or a batch of rows, ask for all of it: `MADV_WILLNEED` (mmap), `F_RDADVISE` read-ahead (pread), or parallel block loads on 32 I/O threads (buffered) | |

  macOS has no io_uring. `F_RDADVISE` and `MADV_WILLNEED` start asynchronous reads in the kernel; the buffered mode's I/O threads are the user-space equivalent, with the thread count as the queue depth.
- **Workloads**, 8 threads (scenarios in `bench/scenarios/io-*.toml`, suite `io-study`):
  - **Random k-hop**: 1,000 queries from uniformly random sources on Twitter-2010 (fixed topology, input order), 2 hops over in- and out-edges. Every entry read is summed, so lists are read in every mode. **Cold** queries start from an empty page cache; **steady** queries come after two warm-up passes of 1,000 other queries in the same process. The topology is 11.8 GiB, but the queries touch about 3 GiB of it (186,505 distinct 16 KiB blocks on the cold run), so this is the in-memory regime.
  - **Random row fetch**: 1,000 batches of 1,024 uniformly random rows (512 bytes: one node's 128 float32 features) from ogbn-papers100M's 57 GB feature file, 3.5× RAM, cold. This is the larger-than-RAM case.
  - **Sequential scans**: summing the 57 GB feature file in 4 MiB chunks, and PageRank (20 iterations, pull over `in`) on Twitter-2010, both cold.
- **Machine**: `ref-mac` (M2, 4P + 4E cores, 16 GB, internal 1 TB SSD, macOS 26.7), recorded 2026-12-14 with `mediaanalysisd` and `spotlightknowledged` stopped. 3 repetitions per scenario, page cache dropped before each (`purge`, verified by the harness). The largest relative MAD of kernel time was 7.9%. Results are in `bench/results/history/ref-mac.jsonl`.
- **Correctness**: each scenario checks its result: k-hop entry counts and ID sums, row and scan checksums, the PageRank sum. All modes produced identical results.

## Results

### Random k-hop, Twitter-2010

| Mode | Cold: s | Cold: queries/s | Cold: p50 ms | Cold: p99 ms | Steady: s | Steady: queries/s | Steady: p50 ms | Steady: p99 ms | Peak RSS GiB |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| mmap | 8.51 | 118 | 7.4 | 496 | 2.07 | 483 | 2.4 | 262 | 0.0 |
| mmap-random | 8.34 | 120 | 3.4 | 308 | 1.96 | 511 | 1.8 | 167 | 0.0 |
| mmap-prefetch | 5.97 | 167 | 5.6 | 246 | 1.82 | 548 | 2.7 | 170 | 0.0 |
| pread | 6.67 | 150 | 4.2 | 167 | 2.02 | 496 | 3.0 | 195 | 1.4 |
| pread-prefetch | **3.99** | **251** | 5.7 | **99** | **1.70** | **587** | 4.1 | **143** | 1.4 |
| buffered | 7.98 | 125 | 3.7 | 314 | 2.07 | 483 | 2.8 | 178 | 6.6 |
| buffered-prefetch | 7.91 | 126 | 14.9 | 1,576 | 3.71 | 270 | 6.4 | 420 | 6.6 |

Peak RSS excludes file-backed pages. For pread and buffered it includes the offsets, which those modes keep in memory (0.67 GiB), and for buffered the part of its cache that filled.

1. **Cold, asking ahead matters more than the mode.** Reading a hop's lists one fault or one read at a time leaves the SSD mostly idle. Requesting the whole frontier first, with `F_RDADVISE` or `MADV_WILLNEED`, cuts cold time by 40% (pread) and 30% (mmap). Without prefetch, the modes are within 1.3× of each other.
2. **Steady state is a tie.** Once the working set is cached, every mode except buffered-prefetch runs within 1.7–2.1 s, under 25% apart. mmap gets there with no memory of its own; buffered spends 6.6 GiB to match it.
3. **The buffered mode's parallel prefetch hurts latency.** All queries share one FIFO of block requests. A small query waits behind a hub query's hundreds of thousands of blocks, so p99 reaches 1.6 s cold. A real buffered mode needs per-query queues or priorities; the spike's doesn't have them.
4. **Default read-around hurts random access.** With no hint, mmap's p50 is twice that of `MADV_RANDOM` (7.4 vs 3.4 ms cold) [inference: macOS reads clusters around each fault; fault counts are equal, the bytes behind them are not recorded].

### Random row fetch, ogbn-papers100M features (57 GB)

| Mode | s | rows/s | Batch p50 ms | Batch p99 ms | Peak RSS GiB | I/O |
| :--- | ---: | ---: | ---: | ---: | ---: | :--- |
| mmap | 27.17 | 37,694 | 157.2 | 530.1 | 0.04 | 898,273 faults |
| mmap-random | 13.52 | 75,714 | 108.2 | 128.4 | 0.04 | 892,716 faults |
| mmap-prefetch | 6.02 | 170,098 | 46.0 | 63.9 | 0.04 | 892,865 faults |
| pread | 13.24 | 77,349 | 102.9 | 130.0 | 0.01 | |
| pread-prefetch | **5.00** | **204,990** | **39.3** | 51.7 | 0.01 | |
| buffered4k | 11.70 | 87,505 | 93.2 | 106.8 | 3.87 | 987,140 block reads, 36,860 hits |
| buffered4k-prefetch | 5.22 | 196,341 | 41.5 | **46.9** | 3.87 | 987,654 block reads |
| buffered-prefetch (16 KiB) | 6.23 | 164,334 | 48.6 | 62.9 | 8.05 | 913,460 block reads |

5. **Larger than RAM, mmap is not the problem; synchronous faults are.** One read at a time per thread gives 76–88K rows/s in every mode that avoids read-around. Prefetching a batch gives 164–205K rows/s. mmap with `MADV_WILLNEED` (and no `MADV_RANDOM`; the combination was not run) reaches 83% of the best, pread with `F_RDADVISE`. On this machine, the costs Crotty et al. measured on Linux (TLB shootdowns, eviction limits) did not show up as more than that gap [inference; Linux is pending].
6. **Without a hint, mmap reads twice as much.** Plain mmap ran at half the speed of `MADV_RANDOM` with the same number of faults: read-around brings in neighbors that are never used [inference from equal faults at half the rate].
7. **The block cache helps little on uniform random rows.** Small blocks matter: 4 KiB blocks beat 16 KiB ones by 19% with prefetch, because they read less per row. Without prefetch, buffered4k is 13% faster than pread, probably because it reads 4 KiB where the OS reads a 16 KiB page [inference]. With prefetch, it is 4% slower. The cache itself served 3.6% of rows: in this run it filled to 3.9 GiB, and even full, 8 GiB covers at most 15% of a 53 GiB file under uniform access.

### Sequential scans

| Mode | Feature file scan (57 GB): s | GB/s | PageRank on Twitter-2010: s | Peak RSS GiB (PageRank) |
| :--- | ---: | ---: | ---: | ---: |
| mmap | 60.3 | 0.94 | 38.6 | 1.1 |
| mmap-sequential | 55.1 | 1.03 | **37.2** | 1.1 |
| pread | 17.0 | 3.34 | 39.5 | 7.1 |
| buffered | **16.9** | **3.36** | 44.0 | 12.6 |

8. **For a scan larger than RAM, mmap is 3.3× slower.** Faulting 57 GB in costs 3.47M page faults and reaches 1.0 GB/s even with `MADV_SEQUENTIAL`. 4 MiB positioned reads reach 3.35 GB/s, with or without the page cache.
9. **For a scan that fits, it doesn't matter.** PageRank reads Twitter-2010's 5.9 GB `in` partition 20 times. The first pass is a cold scan and the rest hit memory. All modes land within 37–44 s, mmap fastest. Buffered is slowest, probably because every later pass copies 5.9 GB out of its cache under a lock per block, where mmap reads in place [inference]. The pread and buffered RSS figures include the spike's per-task read buffers, which this study did not optimize.

## Recommendations for M0-41

| Decision | Recommendation | Evidence |
| :--- | :--- | :--- |
| `io_mode` default | `mmap` | Within 22% of the best mode in steady state (7% with prefetch), with no memory of its own (finding 2); with hints, within 1.2× of the best larger-than-RAM random fetch and 1.5× of the best cold k-hop (findings 1, 5); fastest for in-memory scans (finding 9) |
| What the mmap path must do | `MADV_RANDOM` on neighbor lists and feature columns; `MADV_WILLNEED` for a frontier or a batch before reading it; positioned reads, not faults, for sequential scans of a file larger than free memory | Findings 4–6: on random rows, 2× from `MADV_RANDOM` and 4.5× from `MADV_WILLNEED` over plain mmap. Finding 8: 3.3× for scans |
| `auto` | Ship it, narrowly: per operator, not per bundle. Random and repeated access goes through the map with the hints above; large cold sequential scans go through positioned reads. Both are rules decided by the operator, not runtime measurement | The only pattern where the mode itself decides the result is the large scan (finding 8) |
| `buffered` (own cache, direct I/O) | Keep as an option, not a default, until Linux results exist. If kept, it needs per-query I/O queues and pinned, zero-copy blocks | Its only win was 13% over plain pread on random rows without prefetch, from reading 4 KiB blocks; with prefetch it trailed pread. It held 4–8 GiB of memory, and its shared prefetch queue hurt tail latency (findings 3, 7, 9). Its case rests on Linux eviction behavior, which #6 will measure |

To revisit when [#6](https://github.com/jasonsgraham/hopgraph/issues/6) provides the machines: the same 30 scenarios on Linux (with O_DIRECT and io_uring) and Windows. The mmap default stands or falls on whether Linux shows the eviction costs that macOS didn't.

## Reproducing

```console
$ HOPGRAPH_DATA=bench/data bench/datasets/fetch ogbn-papers100M        # node_feat.f32 (57 GB) among its outputs
$ cargo build --release --manifest-path spikes/csr/Cargo.toml
$ HOPGRAPH_DATA=bench/data bench/run --suite io-study --wait-idle 30    # about 35 minutes
```

The k-hop and PageRank scenarios read the Twitter-2010 CSR build in `$HOPGRAPH_DATA/csr/twitter-2010/none`. If it is missing, their artifact entry prints the build command.
