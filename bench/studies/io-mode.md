# Study: I/O mode (M0-36)

[#28](https://github.com/jasonsgraham/hopgraph/issues/28). This study compares mmap with positioned reads (`pread`), with and without a block cache of the engine's own and with read-ahead requests, on three access patterns: random k-hop queries on Twitter-2010 on 16 GB, random feature-row fetch from ogbn-papers100M, and sequential scans (architecture §1.3). It is input to M0-41 for the `io_mode` default and whether `auto` ships.

**Scope: macOS and Linux.** The task asks for all three OSes; Windows has no machine yet ([#6](https://github.com/jasonsgraham/hopgraph/issues/6)). The Linux machine is a borrowed 2012 laptop, not the planned `ref-linux`, and its SSD's random-read throughput drifts by up to 2–3× over minutes (finding 10). The Linux conclusions therefore rest only on effects of 2× or more, or on bytes read.

## Method

- **Code**: the CSR spike ([`spikes/csr`](../../spikes/csr/README.md)), extended with the reader modes below, a k-hop kernel, and `rows` and `scan` workloads. All three workloads read through the same reader code.
- **Modes**:

  | Mode | How data is read | Cache |
  | :--- | :--- | :--- |
  | `mmap` | Page faults on a read-only mapping; `mmap-random` and `mmap-sequential` add `MADV_RANDOM` or `MADV_SEQUENTIAL` for the whole mapping | OS page cache |
  | `pread` | Positioned reads into per-thread buffers | OS page cache |
  | `buffered` | Positioned reads that bypass the page cache (`F_NOCACHE` on macOS, `O_DIRECT` on Linux) into a fixed-size block cache: 8 GiB, sharded, CLOCK eviction, 16 KiB blocks (`buffered4k`: 4 KiB) | Its own; charged to the process |
  | `uring`, `uring-direct` (Linux) | A k-hop hop's lists or a batch of rows read as one io_uring batch: ranges sorted and merged, 32 reads in flight per thread. `uring-direct` opens the files with `O_DIRECT` and reads whole 4 KiB blocks | OS page cache; none for `uring-direct` |
  | `-prefetch` | Before reading a k-hop frontier or a batch of rows, ask for all of it: `MADV_WILLNEED` (mmap), read-ahead (pread: `F_RDADVISE` on macOS, `POSIX_FADV_WILLNEED` on Linux), or parallel block loads on 32 I/O threads (buffered) | |

  macOS has no io_uring. `F_RDADVISE`, `POSIX_FADV_WILLNEED`, and `MADV_WILLNEED` start asynchronous reads in the kernel; the buffered mode's I/O threads are the user-space equivalent, with the thread count as the queue depth.
- **Workloads**, 8 threads (scenarios in `bench/scenarios/io-*.toml`, suite `io-study`; the io_uring scenarios are suite `io-study-linux`):
  - **Random k-hop**: 1,000 queries from uniformly random sources on Twitter-2010 (fixed topology, input order), 2 hops over in- and out-edges. Every entry read is summed, so lists are read in every mode. **Cold** queries start from an empty page cache; **steady** queries come after two warm-up passes of 1,000 other queries in the same process. The topology is 11.8 GiB, but the queries touch about 3 GiB of it (186,505 distinct 16 KiB blocks on the cold run), so this is the in-memory regime.
  - **Random row fetch**: 1,000 batches of 1,024 uniformly random rows (512 bytes: one node's 128 float32 features) from ogbn-papers100M's 57 GB feature file, 3.5× RAM, cold. This is the larger-than-RAM case.
  - **Sequential scans**: summing the 57 GB feature file in 4 MiB chunks, and PageRank (20 iterations, pull over `in`) on Twitter-2010, both cold.
- **Machines**:
  - `ref-mac` (M2, 4P + 4E cores, 16 GB, internal 1 TB SSD, macOS 26.7), recorded 2026-12-14 with `mediaanalysisd` and `spotlightknowledged` stopped. 3 repetitions per scenario, page cache dropped before each (`purge`, verified by the harness). The largest relative MAD of kernel time was 7.9%.
  - `pop-os` ([`pop-os.json`](../machines/pop-os.json): MacBook Pro 9,2 from 2012, Intel i5-3210M with 2 cores and 4 threads, 16 GB, SATA SSD, Pop!_OS 24.04, kernel 6.18, ext4), recorded 2026-12-15 with its Docker services, an agent gateway, and qBittorrent stopped, swap off, and the `performance` governor. That left about 11 GB available. The page cache was dropped before each repetition (`drop_caches`). The scenarios ran unchanged, so 8 threads share 4 hardware threads. The relative MAD of kernel time was at most 4.7%, except for six scenarios between 11% and 35% (marked).

  Results are in `bench/results/history/<machine>.jsonl`.
- **Correctness**: each scenario checks its result: k-hop entry counts and ID sums, row and scan checksums, the PageRank sum. All modes produced identical results on both machines.

## Results: macOS (`ref-mac`)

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

## Results: Linux (`pop-os`)

### Random k-hop, Twitter-2010

| Mode | Cold: s | Cold: queries/s | Cold: p50 ms | Cold: p99 ms | Cold: GB read | Steady: s | Steady: queries/s | Steady: p50 ms | Steady: p99 ms | Peak RSS GiB |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| mmap | 36.56 | 27 | 49.3 | 2,697 | 8.1 | 5.99 | 167 | 7.9 | 798 | 0.0 |
| mmap-random | 39.34 (MAD 16%) | 25 | 13.4 | 1,967 | 2.2 | 10.58 (MAD 11%) | 95 | 9.8 | 859 | 0.0 |
| mmap-prefetch | 10.88 | 92 | 25.2 | 842 | 2.9 | **3.84** | **260** | 14.3 | **311** | 0.0 |
| pread | 18.98 | 53 | 16.4 | 755 | 2.1 | 11.83 (MAD 27%) | 85 | 22.7 | 1,618 | 0.9 |
| pread-prefetch | **7.90** | **127** | 20.3 | **519** | 2.0 | 7.14 | 140 | 12.3 | 536 | 0.9 |
| buffered | 23.80 | 42 | 15.1 | 1,141 | 3.0 | 11.16 | 90 | 12.4 | 961 | 6.0 |
| buffered-prefetch | 20.49 | 49 | 60.2 | 2,285 | 3.1 | 12.78 | 78 | 26.1 | 1,180 | 6.0 |
| uring | 18.81 | 53 | 54.0 | 877 | 2.0 | 5.84 | 171 | 14.8 | 532 | 0.9 |
| uring-direct | 86.65 | 12 | 296.6 | 5,496 | 21.2 | 82.09 | 12 | 262.5 | 6,484 | 1.0 |

"GB read" is block input counted by the kernel during the measured pass. The steady pass also reads, because its 1,000 queries start from new sources: 0.7–1.2 GB in every mode except `uring-direct`, which read 26.7 GB.

### Random row fetch, ogbn-papers100M features (57 GB)

| Mode | s | rows/s | Batch p50 ms | Batch p99 ms | Peak RSS GiB | GB read | Major faults |
| :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| mmap | 475.02 | 2,156 | 3,456.1 | 6,260.8 | 0.01 | 99.6 | 809,791 |
| mmap-random | 41.56 | 24,640 | 330.1 | 367.7 | 0.01 | 4.0 | 987,143 |
| mmap-prefetch | **22.90** | **44,715** | **181.0** | **253.7** | 0.01 | 4.0 | 4 |
| pread | 76.28 (MAD 35%) | 13,424 | 803.4 | 915.2 | 0.01 | 4.1 | |
| pread-prefetch | 23.02 | 44,484 | 181.2 | 255.3 | 0.01 | 4.0 | |
| buffered4k | 41.81 | 24,493 | 332.0 | 364.2 | 3.85 | 4.0 | |
| buffered4k-prefetch | 31.37 (MAD 18%) | 32,646 | 183.0 | 709.6 | 3.85 | 4.0 | |
| buffered-prefetch (16 KiB) | 56.56 | 18,105 | 371.1 | 2,670.4 | 8.03 | 15.0 | |
| uring | 75.70 (MAD 14%) | 13,527 | 664.9 | 2,327.2 | 0.01 | 4.1 | |
| uring-direct | 89.26 | 11,472 | 709.7 | 936.9 | 0.04 | 4.2 | |

### Sequential scans

| Mode | Feature file scan (57 GB): s | GB/s | PageRank on Twitter-2010: s | Peak RSS GiB (PageRank) |
| :--- | ---: | ---: | ---: | ---: |
| mmap | 287.5 | 0.20 | **153.5** | 1.1 |
| mmap-sequential | 195.8 | 0.29 | 176.0 | 1.1 |
| pread | **107.0** | **0.53** | 189.6 | 2.2 |
| buffered | 116.4 | 0.49 | 229.5 | 7.7 |

### Interleaved probe (unrecorded)

Scenarios run one after another, each with its 3 repetitions back to back. Repetitions agree with each other, but scenarios recorded an hour apart may not. To separate the modes from drift, the same cold workloads were run once more in turns. Each round runs every mode once, in this order, with the page cache dropped before each run. It took 18 minutes, after the recorded session, under the same conditions:

| Workload | Mode | Round 1: s | Round 2: s | Round 3: s |
| :--- | :--- | ---: | ---: | ---: |
| Row fetch | pread-prefetch | 54.6 | 70.8 | 32.7 |
| | mmap-prefetch | 32.6 | 43.3 | 26.9 |
| | uring | 40.9 | 23.1 | 38.8 |
| | uring-direct | 50.5 | 23.6 | 65.1 |
| | buffered4k-prefetch | 72.9 | 31.2 | 71.0 |
| Cold k-hop | pread-prefetch | 16.0 | 8.3 | 8.6 |
| | uring | 10.9 | 8.8 | 8.9 |
| | uring-direct | 53.2 | 72.1 | 59.5 |

10. **The device decides small differences on this machine.** The same cold row fetch with pread-prefetch took 32.7–70.8 s from round to round, 2.2× apart, and the recorded 23.0 s is faster than any round. Random 4 KiB reads on this SATA SSD vary over minutes [inference: thermal throttling or background work in the drive; the drive's temperature was not read]. Below, only differences of 2× or more, or differences in bytes read, are findings.
11. **Cold k-hop: asking ahead matters even more than on macOS.** `POSIX_FADV_WILLNEED` cuts pread from 19.0 to 7.9 s (2.4×), and `MADV_WILLNEED` cuts mmap from 36.6 to 10.9 s (3.4×). Plain mmap reads 8.1 GB where pread reads 2.1 GB: about 135 KB of read-around per fault, which matches Linux's default 128 KiB read-ahead. `MADV_RANDOM` brings it back to 2.2 GB but makes every 4 KiB page its own synchronous fault (532,249 of them), so it is no faster. Only `MADV_WILLNEED` fixes both.
12. **Steady state: mmap with `MADV_WILLNEED` is fastest, 1.9× ahead of pread with prefetch** (3.84 vs 7.14 s, p99 311 vs 536 ms). On macOS the modes tied (finding 2). On this 2-core CPU, copying every list into a buffer costs time that mmap, reading in place, does not spend [inference].
13. **Larger than RAM, plain mmap is 21× slower than with a hint.** It reads 99.6 GB to fetch 0.5 GB of rows, about 123 KB per fault. On macOS the same mistake cost 2× (finding 6). `MADV_RANDOM` reads the same 4.0 GB as pread (41.6 s), and `MADV_WILLNEED` ties pread with `POSIX_FADV_WILLNEED` (22.9 vs 23.0 s). In the probe, mmap-prefetch beat pread-prefetch in all three rounds. The eviction costs Crotty et al. measured, such as TLB shootdowns, did not show: faulting row by row with `MADV_RANDOM` matched direct 4 KiB reads into a cache of the engine's own (41.6 vs 41.8 s) [inference: shootdown cost grows with core count, and this machine has 2 cores].
14. **Scans repeat macOS.** For the 57 GB file, positioned reads run 1.8–2.7× faster than mmap (0.53 vs 0.29 and 0.20 GB/s; finding 8). For PageRank, which fits, mmap is fastest (153.5 s vs 189.6 for pread and 229.5 for buffered; finding 9).
15. **The buffered mode wins nowhere on Linux either.** On cold k-hop it is 2.6–3.0× slower than pread-prefetch, in steady state 1.6–1.8× slower, and on PageRank the slowest. On rows, buffered4k-prefetch was within the probe's noise of pread-prefetch, while holding 3.6–8 GB of memory of its own.
16. **io_uring through the page cache matches advisory read-ahead and does not beat it.** In the probe it tracked pread-prefetch on cold k-hop (8.8–10.9 s against 8.3–16.0 s) and on rows (23.1–40.9 s against 32.7–70.8 s), with no consistent winner. Its recorded runs (18.8 s and 75.7 s) came in the session's last 40 minutes and are about 2× slower than the probe; finding 10 accounts for that, since the probe alternates modes. With 32 reads in flight on each of 8 threads, the SATA drive's 32-command queue is the limit, not the way reads are submitted.
17. **Direct io_uring without a cache loses on graphs.** k-hop took 86.7 s cold and 82.1 s steady, 11× slower than pread-prefetch in the recorded runs and 3–9× in the probe. It read 21–27 GB where pread read 0.7–2 GB, because every query reads the hubs' lists from the drive again, rounded to 4 KiB. On rows, which have no reuse, it stayed within the probe's noise. Direct reads need a cache of the engine's own, which is the buffered mode, and finding 15 shows that this cache does not pay off.

## Recommendations for M0-41

| Decision | Recommendation | Evidence |
| :--- | :--- | :--- |
| `io_mode` default | `mmap` | macOS: within 22% of the best mode in steady state, with no memory of its own (finding 2); with hints, within 1.2× of the best larger-than-RAM random fetch and 1.5× of the best cold k-hop (findings 1, 5); fastest for in-memory scans (finding 9). Linux: fastest in steady state (finding 12), tied for the best larger-than-RAM fetch with a hint (finding 13), fastest for in-memory scans (finding 14) |
| What the mmap path must do | `MADV_RANDOM` on neighbor lists and feature columns; `MADV_WILLNEED` for a frontier or a batch before reading it; positioned reads, not faults, for sequential scans of a file larger than free memory. On Linux the hints are required, not tuning | macOS: on random rows, 2× from `MADV_RANDOM` and 4.5× from `MADV_WILLNEED` over plain mmap (findings 4–6), and 3.3× for scans (finding 8). Linux: 21× on random rows and 3.4× on cold k-hop (findings 11, 13), and 1.8–2.7× for scans (finding 14). `MADV_RANDOM` and `MADV_WILLNEED` together were not run on either OS |
| `auto` | Ship it, narrowly: per operator, not per bundle. Random and repeated access goes through the map with the hints above; large cold sequential scans go through positioned reads. Both are rules decided by the operator, not runtime measurement | The large scan is the only pattern where the mode itself decides the result, on both OSes (findings 8, 14) |
| `buffered` (own cache, direct I/O) | Don't ship it in v0 | It won nowhere on either OS and holds 4–8 GiB (findings 3, 7, 9, 15). The mmap eviction costs that would justify it did not show on 2 or 8 cores (findings 5, 13). Revisit only if a many-core machine (`ref-linux`) shows them |
| Asynchronous I/O | No io_uring path in v0. `MADV_WILLNEED`, `POSIX_FADV_WILLNEED`, and `F_RDADVISE` are the asynchronous reads | Through the page cache, io_uring matched advisory read-ahead and did not beat it (finding 16). Direct io_uring needs the engine's own cache (finding 17), which `buffered` shows does not pay off. Revisit on NVMe, whose deeper device queues are the case io_uring is built for |

To revisit when [#6](https://github.com/jasonsgraham/hopgraph/issues/6) provides the machines: Windows, and `ref-linux` (8 cores, NVMe) for the questions this 2-core, SATA machine can't settle: eviction costs at a higher core count, io_uring at deeper device queues, and the differences under 2× that finding 10 hides.

The spike and the harness are ported to Windows ([spikes/csr/README.md](../../spikes/csr/README.md#use), [machines.md](../machines.md#windows-28)), so the Windows half needs only the machine. On Windows the `io-study` suite runs except the three `*-pread-prefetch` scenarios: Windows has no read-ahead request for a file handle, so `--prefetch` with `pread` is refused there. `--advice` maps to file-open hints rather than `madvise`, and the reports carry no major-fault counts.

## Reproducing

```console
$ HOPGRAPH_DATA=bench/data bench/datasets/fetch ogbn-papers100M        # node_feat.f32 (57 GB) among its outputs
$ cargo build --release --manifest-path spikes/csr/Cargo.toml
$ HOPGRAPH_DATA=bench/data bench/run --suite io-study --wait-idle 30        # about 35 minutes on ref-mac, 3.5 hours on pop-os
$ HOPGRAPH_DATA=bench/data bench/run --suite io-study-linux --wait-idle 30  # Linux: the io_uring modes, about 40 minutes
```

The k-hop and PageRank scenarios read the Twitter-2010 CSR build in `$HOPGRAPH_DATA/csr/twitter-2010/none`. If it is missing, their artifact entry prints the build command. The interleaved probe runs the same `csr-spike rows` and `csr-spike run --kernel khop` commands as the scenarios, without the harness: for each round, drop the page cache, then run each mode once.
