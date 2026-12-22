# Spike: CSR prototype (M0-20)

[#16](https://github.com/jasonsgraham/hopgraph/issues/16). This throwaway prototype of the Static Tier's topology (architecture §1.1, §1.3, §4.5) answers whether the designed CSR layout can be built, encoded, read, and computed on at the target scale on the 16 GB reference machine. It feeds the topology layout study (M0-35), the I/O mode study (M0-36), the morsel scheduler spike (M0-22), and the factorized-representation spike (M0-37). Per [spikes/README.md](../README.md), nothing here is carried into `crates/` unless a decision record says so.

## What it does

| Part | Code | Design |
| :--- | :--- | :--- |
| Build | [`build.rs`](src/build.rs) | Text edge list (plain or gzip) → u64 keys `(src << 32) \| dst` in buckets by source range, in memory or in temporary files (`--tmp`, out of core), sorted per bucket and written in node order. One pass per partition: `out` + `in` for directed graphs, `both` for undirected ones (each edge in both lists, a self-loop once) |
| Encodings | [`pack.rs`](src/pack.rs) | **fixed**: u32 neighbors. **packed**: blocked delta + bit-packing in 128-entry blocks shared across nodes. Each block header holds the absolute first ID and the bit width. A list's first entry is `zigzag(v - u)`, later entries are gaps to the previous one. Unpacking is NEON (aarch64) or SSE2 (x86-64) over four interleaved lanes |
| Reordering | [`graph.rs`](src/graph.rs) | `degree` (total degree, descending) and `bfs` (from the highest-degree node over the undirected view) permutations. The graph is rebuilt from the identity build, and `old_of_new.u32` maps results back to the input's IDs |
| Readers | [`store.rs`](src/store.rs), [`cache.rs`](src/cache.rs), [`os.rs`](src/os.rs) | `mmap`: zero-copy slices of the mapped files, with an optional `madvise` hint (`--advice random\|sequential`). `pread`: offsets in memory, neighbor data read per node or per morsel into per-thread buffers, through the OS page cache and with no cache of its own. `buffered` (M0-36): the same reads, bypassing the page cache (`F_NOCACHE` on macOS, `O_DIRECT` on Linux), through a block cache of fixed size with CLOCK eviction (`--cache-mib`, `--block-kib`). `--prefetch` asks for a hop's or a batch's data ahead of use: `MADV_WILLNEED`, `F_RDADVISE` / `POSIX_FADV_WILLNEED`, or parallel loads on `--queue-depth` I/O threads. `uring` and `uring-direct` (Linux, [`uring.rs`](src/uring.rs)): a k-hop frontier's lists or a row batch read as one io_uring batch, merged into segments, with `--queue-depth` reads in flight per thread, through the page cache or around it with `O_DIRECT`. All read either encoding (prefetch and io_uring batches: fixed only) |
| Kernels | [`kernels/`](src/kernels/) | Pull PageRank (fixed iterations, optional decoded cache), direction-optimizing BFS (GAPBS heuristic), Afforest WCC, degree-ordered triangle count on the simple undirected view, and random k-hop queries (M0-36). Parallel with rayon over 4,096-node morsels, k-hop over queries |
| File workloads | [`files.rs`](src/files.rs) | `rows`: random row fetch in batches (GNN feature gathering); `scan`: parallel sequential scan. Through the same readers (M0-36) |

Files per partition `p`: `p.offsets` (u64 × (n + 1)), `p.fixed` (u32 per entry), `p.blocks` (16-byte headers), `p.words` (packed u32 words). All are little-endian and start at offset 0, so mapped arrays are page-aligned. `meta.json` records the node and edge counts, sizes, the bit-width histogram, and build times.

## Use

```console
$ cargo build --release --manifest-path spikes/csr/Cargo.toml
$ B=spikes/csr/target/release/csr-spike D=$HOPGRAPH_DATA
$ $B build --input $D/soc-LiveJournal1/soc-LiveJournal1.txt --out $D/csr/soc-LiveJournal1/none --directed
$ $B build --input $D/twitter-2010/twitter-2010.txt.gz --out $D/csr/twitter-2010/none --directed --tmp /fast/scratch
$ $B reorder --from $D/csr/soc-LiveJournal1/none --out $D/csr/soc-LiveJournal1/bfs --by bfs
$ $B run --graph $D/csr/soc-LiveJournal1/bfs --kernel pagerank --io pread --encoding packed [--decoded-cache] [--dump scores.f64]
$ $B run --graph $D/csr/twitter-2010/none --kernel khop --hops 2 --queries 1000 --io buffered --cache-mib 8192 --prefetch
$ $B rows --file $D/ogbn-papers100M/node_feat.f32 --row-bytes 512 --batch 1024 --batches 1000 --io mmap --advice random
$ $B scan --file $D/ogbn-papers100M/node_feat.f32 --io pread
$ $B rows --file $D/ogbn-papers100M/node_feat.f32 --io uring-direct --queue-depth 32   # Linux
$ $B stats --graph $D/csr/soc-LiveJournal1/bfs
```

**Windows** ([#28](https://github.com/jasonsgraham/hopgraph/issues/28), [`os.rs`](src/os.rs)). Every reader runs on Windows except `uring`. The platform calls differ:

| Need | macOS / Linux | Windows |
| :--- | :--- | :--- |
| Positioned read | `pread` | `ReadFile` with an offset on a handle opened `FILE_FLAG_OVERLAPPED`, waited on a per-thread event. On a handle opened for synchronous I/O, Windows serializes the reads per handle, so the threads would take turns |
| Map hint (`--advice`) | `madvise` | No hint for a mapping; the file is opened `FILE_FLAG_RANDOM_ACCESS` or `FILE_FLAG_SEQUENTIAL_SCAN` before it is mapped, a cache-manager hint the memory manager may ignore for mapped views. The study measures whether it does |
| `--prefetch` with mmap | `MADV_WILLNEED` per range | One `PrefetchVirtualMemory` call for all ranges |
| `--prefetch` with pread | `F_RDADVISE` / `POSIX_FADV_WILLNEED` | Unsupported: Windows has no read-ahead request for a file handle |
| `buffered` (bypass the page cache) | `F_NOCACHE` / `O_DIRECT` | `FILE_FLAG_NO_BUFFERING` |
| Page-in counters in the report | `getrusage` | None: Windows counts hard faults only through event tracing |

`run`, `rows`, and `scan` print a JSON report: open, prepare (decode cache, triangle orientation, warm-up passes), and kernel time, the result summary, and what the I/O mode did (major faults; cache hits, misses, and prefetched blocks). Under the benchmark harness they also write those numbers to `$HOPGRAPH_BENCH_METRICS` ([bench/harness.md](../../bench/harness.md)), so M0-35 and M0-36 can measure them as scenarios. `--dump` writes the full per-node result in input-ID order (PageRank f64, BFS distances u32, WCC canonical labels u32).

## Verification

- **Unit and end-to-end tests** (`cargo test --release`, run in CI on Linux x86-64, macOS arm64, and Windows x86-64 and arm64):
  - every bit width round-trips through pack and both unpackers (SIMD and portable);
  - lists that span, share, and fill blocks decode exactly, in any access order;
  - a skewed random graph with hubs, duplicate edges, self-loops, and isolated nodes is built in memory and out of core, directed and undirected, in all three node orders. Every kernel is checked against naive implementations under every reader (mmap with and without a hint, pread, buffered with a 16-block cache that evicts constantly, and on Linux io_uring with 4 reads in flight, with and without `O_DIRECT`, the latter on k-hop and rows only) and both encodings, with and without the decoded cache, and k-hop with and without prefetching;
  - `rows` and `scan` return the file's own word sums under every reader, with and without prefetching, on a file no block or chunk size divides;
  - the parser rejects malformed lines and IDs above 2^31 − 1.

  Breaking the bottom-up BFS level, or the sign of the zigzag decode, makes the tests fail.
- **NetworKit 11.3 on soc-LiveJournal1** ([`verify/networkit_check.py`](verify/networkit_check.py), the done-when check). Each of the 3 node orders × 3 readers (mmap fixed, mmap packed, pread packed) matches NetworKit:
  - PageRank, 20 iterations: L1 distance 2.0 × 10⁻¹³, top 100 in the same order;
  - BFS from node 0: identical distances (4,400,347 nodes reached);
  - WCC: identical components (1,876);
  - triangle count: 285,730,264, equal to NetworKit's and to SNAP's published count.

  ```console
  $ python3 -m venv spikes/csr/.venv && spikes/csr/.venv/bin/pip install -r spikes/csr/verify/requirements.txt
  $ spikes/csr/.venv/bin/python spikes/csr/verify/networkit_check.py --edges $D/soc-LiveJournal1/soc-LiveJournal1.txt \
      --directed --csr $B --graph $D/csr/soc-LiveJournal1/none --graph $D/csr/soc-LiveJournal1/degree \
      --graph $D/csr/soc-LiveJournal1/bfs --triangles 285730264
  ```

  NetworKit 11.3 quirks found on the way: its PageRank normalizes the final vector to sum 1 (the spike doesn't, so the check normalizes before comparing). `TriangleEdgeScore` segfaults on LiveJournal, and `graphtools.toUndirected` returns 17.7M edges where the simple undirected graph has 42.85M. The check therefore reads the file as undirected and counts triangles from local clustering coefficients.
- **com-Orkut**: 627,584,181 triangles over 117,185,083 simple undirected edges with both encodings, equal to SNAP's published counts.
- **twitter-2010** (built out of core on the 16 GB reference machine): every kernel gives identical results with both encodings:
  - PageRank sum 0.919479;
  - BFS from node 0 reaches 35,016,138 nodes at depth 15;
  - WCC finds one component;
  - 34,824,916,864 triangles over 1,202,513,046 simple undirected edges, equal to the published count ([CTTP, Park et al., CIKM 2014](https://datalab.snu.ac.kr/cttp/)).

## Builds

All builds were made from the pinned inputs (`bench/datasets/datasets.lock`), with the largest IDs at 41.6M (Twitter-2010). Sizes are MiB per partition, offsets included; `packed/fixed` is the size ratio; "bits" is the mean block width.

| Dataset | Order | Partition | Entries | Max degree | Fixed | Packed | packed/fixed | Bits |
| :--- | :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| soc-LiveJournal1 | none | `out` | 68,993,773 | 20,293 | 300 | 218 | 0.73 | 21.0 |
| soc-LiveJournal1 | none | `in` | 68,993,773 | 13,906 | 300 | 216 | 0.72 | 20.8 |
| soc-LiveJournal1 | degree | `out` | 68,993,773 | 20,293 | 300 | 212 | 0.71 | 20.3 |
| soc-LiveJournal1 | degree | `in` | 68,993,773 | 13,906 | 300 | 211 | 0.70 | 20.1 |
| soc-LiveJournal1 | bfs | `out` | 68,993,773 | 20,293 | 300 | 212 | 0.71 | 20.3 |
| soc-LiveJournal1 | bfs | `in` | 68,993,773 | 13,906 | 300 | 211 | 0.70 | 20.1 |
| com-Orkut | none | `both` | 234,370,166 | 33,313 | 917 | 610 | 0.66 | 20.0 |
| com-Orkut | degree | `both` | 234,370,166 | 33,313 | 917 | 581 | 0.63 | 18.9 |
| com-Orkut | bfs | `both` | 234,370,166 | 33,313 | 917 | 593 | 0.65 | 19.4 |
| twitter-2010 | none | `out` | 1,468,365,182 | 2,997,469 | 5,919 | 3,567 | 0.60 | 17.6 |
| twitter-2010 | none | `in` | 1,468,365,182 | 770,155 | 5,919 | 3,945 | 0.67 | 19.7 |
| twitter-2010 | degree | `out` | 1,468,365,182 | 2,997,469 | 5,919 | 3,373 | 0.57 | 16.5 |
| twitter-2010 | degree | `in` | 1,468,365,182 | 770,155 | 5,919 | 3,726 | 0.63 | 18.5 |
| twitter-2010 | bfs | `out` | 1,468,365,182 | 2,997,469 | 5,919 | 3,562 | 0.60 | 17.5 |
| twitter-2010 | bfs | `in` | 1,468,365,182 | 770,155 | 5,919 | 3,980 | 0.67 | 19.9 |

Twitter-2010's topology-only size (`out` + `in`, no edge IDs) is 11.6 GiB fixed and 7.3 GiB packed, against PLAN's "≤ 12 GB" bundle-size target.

## Findings for the studies

1. **Packed blocks are wide** (M0-35). The encoding saves 27–43%, because the mean block width is 16.5–21 bits where raw IDs need 23–26. Low-degree nodes share blocks (architecture §1.1), and each node's first entry, `zigzag(v − u)`, is about as wide as a raw ID. One such entry sets the width for the whole block. Options for the study: patched frame-of-reference (store a block's few wide entries as exceptions), a separate width for list-start entries, or per-node blocks above a degree threshold.
2. **Reordering barely helps compression.** Degree order narrows blocks by about 1 bit; BFS order doesn't beat the input order on Twitter-2010. Its effect on kernel speed is for M0-35 to measure through the harness.
3. **Builds are bound by the drive** on `ref-mac`'s external USB disk. That disk also slowed to a few MB/s after sustained writes, which made it unusable for the Twitter-2010 build (bench/machines.md). The builds above were made on the internal SSD.
4. **SIMD decode needs explicit intrinsics.** LLVM vectorized the portable unpack loop only in part (176 scalar shifts left on aarch64); the NEON and SSE2 versions vectorize every lane operation.
5. **The pread reader has no cache.** Per-node random access (top-down BFS, triangle counting) makes one read per node: the baseline the buffered mode of M0-36 improves on.

Speed numbers belong to the harness. The topology layout study ([bench/studies/topology-layout.md](../../bench/studies/topology-layout.md), M0-35) and the I/O mode study ([bench/studies/io-mode.md](../../bench/studies/io-mode.md), M0-36) run the spike as `bench/scenarios` over these builds, which scenarios declare as artifacts.
