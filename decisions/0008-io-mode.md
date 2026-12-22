# 0008: `io_mode` default and `auto`

- **Status**: accepted (Windows not yet measured; see Consequences)
- **Date**: 2026-12-21
- **Owner**: STOR; sign-off: ARCH (Jason Graham)
- **Issue**: #31 (M0-41); evidence from #28 (M0-36)

## Context

HopGraph reads bundle and attached files through the VFS (architecture §1.3, §10). The provisional design had two modes: `mmap`, which hands paging to the OS, and `buffered`, positioned reads into a block cache of the engine's own charged to `memory_limit`, motivated by mmap's costs on larger-than-RAM random access (Crotty, Leis & Pavlo, CIDR 2022). PLAN asks for the `io_mode` default and whether an `auto` mode ships.

## Options

| Option | Summary | Pros | Cons |
| :--- | :--- | :--- | :--- |
| `mmap` | Read-only maps, OS page cache | No memory of its own; reads in place | Read-around wastes I/O on random access without hints; faulting a larger-than-RAM scan is slow |
| `pread` | Positioned reads into per-thread buffers, OS page cache | Fastest larger-than-RAM scans | Copies every read; keeps offsets in memory |
| `buffered` | Direct I/O (`F_NOCACHE`, `O_DIRECT`) into an 8 GiB block cache | Control over eviction | Holds 4–8 GiB; won nowhere |
| io_uring (Linux) | Batched reads, through the page cache or direct | Deep queues | Matched advisory read-ahead through the page cache; direct reads need the buffered cache |
| `auto` | Choose per access pattern | Best of each where they differ | Only worth it where the mode decides the result |

The random-access workloads were also run with read-ahead requests for a whole frontier or batch (`MADV_WILLNEED`, `F_RDADVISE`, `POSIX_FADV_WILLNEED`), and mmap with `MADV_RANDOM` and `MADV_SEQUENTIAL`.

## Measurements

[`bench/studies/io-mode.md`](../bench/studies/io-mode.md): 8 threads, page cache dropped before each repetition, 3 repetitions. `ref-mac` (M2, 16 GB, internal SSD), commit `9bcd679`; `pop-os` (i5-3210M, 2 cores, 16 GB, SATA SSD), commit `b4d511b`. Run IDs are in `bench/results/history/<machine>.jsonl`; differences under 2× on `pop-os` are within its drive's drift (study finding 10).

| Workload | mmap, no hint | mmap, best hint | pread, best variant | buffered, best variant | Harness runs (mmap, best hint; pread, best variant) |
| :--- | ---: | ---: | ---: | ---: | :--- |
| Rows from the 57 GB feature file, ref-mac (rows/s) | 37,694 | 170,098 | **204,990** | 196,341 (4 KiB blocks) | `20261214T051634Z-io-rows-papers100M-mmap-prefetch-cold`; `20261214T051955Z-io-rows-papers100M-pread-prefetch-cold` |
| Same, pop-os (rows/s) | 2,156 | **44,715** | 44,484 | 32,646 | `20261215T033806Z-io-rows-papers100M-mmap-prefetch-cold`; `20261215T041112Z-io-rows-papers100M-pread-prefetch-cold` |
| Cold k-hop (2 hops), Twitter-2010, ref-mac (s) | 8.51 | 5.97 | **3.99** | 7.91 | `20261214T050033Z-io-khop-twitter-2010-mmap-prefetch-cold-cold`; `20261214T050505Z-io-khop-twitter-2010-pread-prefetch-cold-cold` |
| Steady k-hop, ref-mac (s) | 2.07 | 1.82 | **1.70** | 2.07 | `20261214T050131Z-io-khop-twitter-2010-mmap-prefetch-steady-cold`; `20261214T050523Z-io-khop-twitter-2010-pread-prefetch-steady-cold` |
| Steady k-hop, pop-os (s) | 5.99 | **3.84** | 7.14 | 11.16 | `20261215T020441Z-io-khop-twitter-2010-mmap-prefetch-steady-cold`; `20261215T022556Z-io-khop-twitter-2010-pread-prefetch-steady-cold` |
| Scan of the 57 GB file, ref-mac (GB/s) | 0.94 | 1.03 (sequential) | 3.34 | **3.36** | `20261214T052314Z-io-scan-papers100M-mmap-sequential-cold`; `20261214T052918Z-io-scan-papers100M-pread-cold` |
| Same, pop-os (GB/s) | 0.20 | 0.29 | **0.53** | 0.49 | `20261215T043006Z-io-scan-papers100M-mmap-sequential-cold`; `20261215T045936Z-io-scan-papers100M-pread-cold` |
| PageRank on Twitter-2010 (fits in memory), ref-mac (s) | 38.6 | **37.2** | 39.5 | 44.0 | `20261214T050852Z-io-pagerank-twitter-2010-mmap-sequential-cold`; `20261214T051253Z-io-pagerank-twitter-2010-pread-cold` |

io_uring on `pop-os` tracked pread with read-ahead (cold k-hop 8.8–10.9 s against 8.3–16.0 s in the interleaved probe), and direct io_uring took 86.7 s cold on k-hop because every query reread the hubs (`20261215T051021Z-io-khop-twitter-2010-uring-direct-cold-cold`).

## Decision

- **`io_mode` default: `mmap`.** With hints it is within 1.2× of the best larger-than-RAM random fetch on macOS and ties it on Linux, it is fastest in steady state on Linux and within 22% on macOS, and it is fastest on scans that fit, all with no memory of its own.
- **The mmap path must give hints; they are required, not tuning.** `MADV_RANDOM` on neighbor lists and feature columns; `MADV_WILLNEED` on a k-hop frontier or a row batch before reading it. Without them, Linux reads 21× slower on random rows.
- **`auto` ships, narrowly, as rules inside the mmap mode, not as a setting value.** Each operator decides by its access pattern: random and repeated access reads through the map with the hints above; a sequential scan of a file larger than free memory uses positioned reads with read-ahead (3.3× faster on macOS, 1.8–2.7× on Linux). Positioned reads go through the same page cache, so nothing is cached twice. No runtime measurement picks the mode.
- **`buffered` does not ship in v0.** It won nowhere on either OS and holds 4–8 GiB. The mmap costs that would justify it (TLB shootdowns, eviction limits) did not show on 2 or 8 cores. The name stays reserved.
- **No io_uring path in v0.** The advisory requests above are the asynchronous reads.

`io_mode` therefore has one legal value, `mmap`, in v0. It stays a setting so that a later mode is a new value rather than a new setting.

## Consequences and doc changes

- [x] architecture.md §1.3: the mmap mode, its hints, the scan rule, and no buffered mode in v0; §6.5 and §10 to match
- [x] `specs/settings.md`: `io_mode` legal values and the buffered-I/O cache removed from `memory_limit`
- [x] PLAN.md M0 decisions table: links this record
- [ ] **Windows is not measured.** Recheck the same `io-study` scenarios when #6 provides a Windows machine: `PrefetchVirtualMemory` and the read-ahead hints of `CreateFileMapping` stand in for `MADV_WILLNEED` and `MADV_RANDOM`. Mapped files exist on every supported OS, so Windows can change how the hints are given, not the default. #28 stays open for it.
- [ ] Revisit `buffered` and io_uring on `ref-linux` (8 cores, NVMe, #6): eviction costs at a higher core count, deeper device queues, and the differences under 2× that `pop-os` couldn't resolve
- [x] M0-40: the bundle format needs nothing beyond aligned files for this mode ([specs/bundle-format.md](../specs/bundle-format.md#binary-files), #30)
