# Study: topology layout (M0-35)

[#27](https://github.com/jasonsgraham/hopgraph/issues/27). This study measures the decode overhead of the compressed (`packed`) topology against the fixed-width one, the decoded cache on and off, and `reorder` none / degree / bfs (architecture §1.1, §1.2, §4.5). It is input to M0-41 for the `topology_encoding` default, the decoded-cache policy, and the `reorder` default.

## Method

- **Code**: the M0-20 CSR spike ([`spikes/csr`](../../spikes/csr/README.md)): pull PageRank (20 iterations, f64), direction-optimizing BFS, Afforest WCC, and degree-ordered triangle count, parallel over 4,096-node morsels. The `packed` encoding is blocked delta + bit-packing, 128 entries per block, NEON unpacking. The decoded cache decodes the packed partitions once into a fixed-width copy before PageRank iterates.
- **Scenarios**: 81 in suite `topology-study` (`bench/scenarios/csr-<kernel>-<graph>-<order>-<encoding>.toml`): 4 kernels × 3 graphs × 3 orders × {fixed, packed}, plus packed with the decoded cache for PageRank. Each reads its CSR build as a harness artifact ([harness.md](../harness.md)). All use `mmap` (`pread` is M0-36), 8 threads.
- **Machine**: `ref-mac` (M2, 4P + 4E cores, 16 GB, internal SSD), recorded on 2026-12-13 with `mediaanalysisd` and `spotlightknowledged` stopped. Results are in `bench/results/history/ref-mac.jsonl`.
- **Cache state**: LiveJournal and Orkut run warm, with 1 warm-up and 5 repetitions. Twitter-2010 runs cold, with 3 repetitions (triangle count: 1). Its fixed topology (11.6 GiB) cannot stay resident next to the kernels' memory on 16 GB, so a warm run would fail the harness's residency check. Twitter times therefore include page faults from the SSD.
- **Metric**: median `reported.kernel_s`, the algorithm time after opening the graph. For triangle count, the time also includes `prepare_s`, which orients the graph into an in-memory fixed-width copy. The decoded-cache columns show decode time and kernel time separately. The largest relative MAD of `kernel_s` over repeated runs was 6.7%.
- **Correctness**: every scenario checks its result where a reference exists: triangle counts on all three graphs, WCC components and BFS reach on LiveJournal and Twitter-2010. All 81 runs passed.

## Results

### Decode overhead

Median seconds; ratios are against fixed in the same order.

| Graph | Kernel | Order | fixed | packed | packed/fixed | packed + cache: decode + kernel | (decode + kernel)/fixed |
| :--- | :--- | :--- | ---: | ---: | ---: | ---: | ---: |
| LJ | PageRank | none | 0.837 | 1.286 | 1.54 | 0.169 + 0.813 | 1.17 |
| LJ | PageRank | degree | 1.038 | 1.484 | 1.43 | 0.156 + 1.024 | 1.14 |
| LJ | PageRank | bfs | 0.813 | 1.267 | 1.56 | 0.168 + 0.801 | 1.19 |
| LJ | BFS | none | 0.042 | 0.123 | 2.92 | | |
| LJ | BFS | degree | 0.047 | 0.146 | 3.11 | | |
| LJ | BFS | bfs | 0.046 | 0.126 | 2.76 | | |
| LJ | WCC | none | 0.282 | 0.364 | 1.29 | | |
| LJ | WCC | degree | 0.287 | 0.376 | 1.31 | | |
| LJ | WCC | bfs | 0.289 | 0.371 | 1.28 | | |
| LJ | Triangles | none | 2.079 | 2.221 | 1.07 | | |
| LJ | Triangles | degree | 2.700 | 2.880 | 1.07 | | |
| LJ | Triangles | bfs | 2.307 | 2.436 | 1.06 | | |
| Orkut | PageRank | none | 2.533 | 3.333 | 1.32 | 0.392 + 2.551 | 1.16 |
| Orkut | PageRank | degree | 2.602 | 3.435 | 1.32 | 0.366 + 2.672 | 1.17 |
| Orkut | PageRank | bfs | 2.082 | 2.993 | 1.44 | 0.388 + 1.986 | 1.14 |
| Orkut | BFS | none | 0.036 | 0.141 | 3.90 | | |
| Orkut | BFS | degree | 0.042 | 0.147 | 3.47 | | |
| Orkut | BFS | bfs | 0.042 | 0.144 | 3.44 | | |
| Orkut | WCC | none | 0.180 | 0.326 | 1.81 | | |
| Orkut | WCC | degree | 0.181 | 0.335 | 1.85 | | |
| Orkut | WCC | bfs | 0.181 | 0.328 | 1.81 | | |
| Orkut | Triangles | none | 10.554 | 10.729 | 1.02 | | |
| Orkut | Triangles | degree | 9.221 | 9.327 | 1.01 | | |
| Orkut | Triangles | bfs | 10.830 | 10.968 | 1.01 | | |
| Twitter | PageRank | none | 38.600 | 44.331 | 1.15 | 10.020 + 31.865 | 1.09 |
| Twitter | PageRank | degree | 52.278 | 62.675 | 1.20 | 9.866 + 44.119 | 1.03 |
| Twitter | PageRank | bfs | 42.919 | 42.908 | 1.00 | 10.881 + 37.280 | 1.12 |
| Twitter | BFS | none | 8.147 | 9.251 | 1.14 | | |
| Twitter | BFS | degree | 9.462 | 10.457 | 1.11 | | |
| Twitter | BFS | bfs | 9.714 | 9.128 | 0.94 | | |
| Twitter | WCC | none | 12.232 | 13.876 | 1.13 | | |
| Twitter | WCC | degree | 12.119 | 15.326 | 1.26 | | |
| Twitter | WCC | bfs | 12.241 | 12.989 | 1.06 | | |
| Twitter | Triangles | none | 418.819 | 284.334 | 0.68 | | |
| Twitter | Triangles | degree | 1062.100 | 1023.152 | 0.96 | | |
| Twitter | Triangles | bfs | 318.121 | 303.194 | 0.95 | | |

1. **In memory, packed costs 1.3–1.8× on scans and 2.8–3.9× on BFS.** PageRank and WCC decode every list once per pass. BFS reads lists one at a time, in both its top-down and bottom-up steps. Low-degree nodes share 128-entry blocks, so reading one short list unpacks the block up to that list. A bottom-up step stops reading a list at the first visited parent, yet still pays to unpack the block [inference from the encoding; per-step costs are not measured].
2. **The decoded cache recovers PageRank to 1.14–1.19× of fixed, decode included.** Decoding takes 0.17 s on LiveJournal and 0.39 s on Orkut, about 3–4 fixed-width iterations, amortized over 20. On Twitter-2010 it takes 10 s. The cache holds the `in` partition fixed-width: 5.5 GiB on Twitter-2010, where PageRank's peak memory rose from 1.1 GiB to 6.6 GiB.
3. **Triangle counting doesn't care.** Its prepare step orients the graph into an in-memory fixed-width copy, so the encoding only changes that one pass (1.01–1.07×).
4. **When the topology doesn't fit in memory, the overhead shrinks.** On Twitter-2010 at 16 GB, cold, packed is within 0.94–1.26× of fixed for PageRank, BFS, and WCC. For triangle count in input order, packed took 284 s against fixed's 419 s, in one repetition each. The fixed run averaged 4.7 busy cores against packed's 7.0, at equal CPU time (1,954 s vs 1,991 s). That points to stalls on page-ins: the 11.6 GiB fixed mapping and the 5 GiB oriented copy don't fit in memory together [inference from the CPU and wall times; page-in counts are not recorded].

### Reordering

Time relative to the input order (`none`), as fixed / packed; triangle count includes prepare.

| Graph | Kernel | degree | bfs |
| :--- | :--- | ---: | ---: |
| LJ | PageRank | 1.24 / 1.15 | 0.97 / 0.99 |
| LJ | BFS | 1.12 / 1.19 | 1.08 / 1.03 |
| LJ | WCC | 1.02 / 1.03 | 1.03 / 1.02 |
| LJ | Triangles | 1.30 / 1.30 | 1.11 / 1.10 |
| Orkut | PageRank | 1.03 / 1.03 | 0.82 / 0.90 |
| Orkut | BFS | 1.17 / 1.04 | 1.16 / 1.02 |
| Orkut | WCC | 1.01 / 1.03 | 1.01 / 1.01 |
| Orkut | Triangles | 0.87 / 0.87 | 1.03 / 1.02 |
| Twitter | PageRank | 1.35 / 1.41 | 1.11 / 0.97 |
| Twitter | BFS | 1.16 / 1.13 | 1.19 / 0.99 |
| Twitter | WCC | 0.99 / 1.10 | 1.00 / 0.94 |
| Twitter | Triangles | 2.54 / 3.60 | 0.76 / 1.07 |

5. **Degree order is slower almost everywhere, because of scheduling.** It puts the hubs in the first morsels. Twitter-2010's triangle count in degree order kept only 1.5 of 8 cores busy, and its PageRank 3.1, against 4.7 in input order. A few morsels with most of the edges serialize the tail. The spike splits work by node count, so this measures the scheduler as much as the order. Degree-aware splitting is M0-22's subject.
6. **BFS order is mixed and small.** Orkut PageRank gains 18%. Elsewhere BFS order lands within −6% to +19% of input order, except Twitter-2010's fixed triangle count at 0.76. That run is one repetition and subject to the page-in stalls of finding 4. The input orders are likely crawl orders that already have locality, leaving a BFS relabeling little to improve [inference: the datasets don't document how their IDs were assigned].

### Bundle sizes

Topology only (`out` + `in`, or `both` for undirected Orkut), offsets included, in MiB. The mean block width is over all packed blocks.

| Graph | Order | fixed | packed | packed/fixed | Mean block width (bits) |
| :--- | :--- | ---: | ---: | ---: | ---: |
| LJ | none | 600 | 434 | 0.72 | 20.9 |
| LJ | degree | 600 | 423 | 0.70 | 20.2 |
| LJ | bfs | 600 | 423 | 0.70 | 20.2 |
| Orkut | none | 917 | 610 | 0.66 | 20.0 |
| Orkut | degree | 917 | 581 | 0.63 | 18.9 |
| Orkut | bfs | 917 | 593 | 0.65 | 19.4 |
| Twitter | none | 11,838 | 7,512 | 0.63 | 18.6 |
| Twitter | degree | 11,838 | 7,099 | 0.60 | 17.5 |
| Twitter | bfs | 11,838 | 7,542 | 0.64 | 18.7 |

Reference formats, MiB:

| Graph | GAPBS `.sg` | NetworKit binary | Notes |
| :--- | ---: | ---: | :--- |
| LJ | 596 | 428 | Both drop LJ's 518,382 duplicate and self-loop edges; the spike keeps them |
| Orkut | 917 | 717 | |
| Twitter | ≈ 11,838 | — | GAPBS's `converter` reached the 14 GiB limit after 261 s; the size follows from the `.sg` layout (8-byte offsets and 4-byte neighbors in both directions), assuming no duplicate edges. NetworKit does not load the graph within 14 GiB (M0-31) |

`.sg` files come from `bench/baselines/gapbs/converter -f <graph>.el [-s] -b <graph>.sg`. NetworKit files come from `networkit.graphio.writeGraph(g, path, Format.NetworkitBinary)` on the simple graph.

7. **Fixed is GAPBS's format.** The fixed encoding has the same layout as `.sg` and the same size, within the duplicate edges.
8. **Packed saves 28–40%.** That roughly ties NetworKit's binary format on LiveJournal (423–434 MiB against 428) and is 15–19% smaller on Orkut. The saving is small because blocks are wide: 17.5–20.9 bits on average, against 22–26 bits for raw IDs. Low-degree nodes share blocks, and each list's first entry, `zigzag(v − u)`, is about as wide as a raw ID. One such entry sets the width of its whole block (spike finding 1). Reordering narrows blocks by at most 1.1 bits.
9. **PLAN's size target, "Twitter-2010 topology ≤ 12 GB", is ambiguous.** Fixed is 11.56 GiB, which is 12.41 GB. It meets the target only if "GB" means GiB, with a 3.7% margin. Packed (7.3 GiB) meets it either way.

### Reference points

Median kernel seconds, 8 threads. Here "best" is the fastest order and encoding, decode time included. GAPBS and NetworKit numbers are their M0-31 baselines, LiveJournal and Orkut only.

| Graph | Kernel | Spike: fixed, none | Spike: best | GAPBS | NetworKit |
| :--- | :--- | ---: | ---: | ---: | ---: |
| LJ | PageRank | 0.837 | 0.813 (bfs, fixed) | 0.378 | 2.885 |
| LJ | BFS | 0.042 | 0.042 (none, fixed) | 0.023 | 0.881 |
| LJ | WCC | 0.282 | 0.282 (none, fixed) | 0.028 | 0.979 |
| LJ | Triangles | 2.079 | 2.079 (none, fixed) | 1.214 | 3.808 |
| Orkut | PageRank | 2.533 | 2.082 (bfs, fixed) | 0.995 | 10.493 |
| Orkut | BFS | 0.036 | 0.036 (none, fixed) | 0.016 | — |
| Orkut | WCC | 0.180 | 0.180 (none, fixed) | 0.022 | 0.747 |
| Orkut | Triangles | 10.554 | 9.221 (degree, fixed) | 8.108 | 13.784 |
| Twitter | PageRank | 38.600 | 38.600 (none, fixed) | — | — |
| Twitter | BFS | 8.147 | 8.147 (none, fixed) | — | — |
| Twitter | WCC | 12.232 | 12.119 (degree, fixed) | — | — |
| Twitter | Triangles | 418.819 | 284.334 (none, packed) | — | — |

10. **The gaps to GAPBS come from the kernels, not the layout.** The spike's fixed encoding is GAPBS's layout. Yet the spike is 1.8–2.6× slower on PageRank and BFS, 8–10× slower on WCC, and 1.1–1.7× slower on triangle count. GAPBS's PageRank keeps scores as `float`, half the bytes per score read of the spike's f64. Its Afforest stops reading a neighborhood after two sampled rounds. These are M5 kernel work, measured against the M0-31 targets (≤ 1.5× GAPBS). The spike beats NetworKit on every kernel both ran.
11. **Neither reference runs Twitter-2010 on 16 GB.** GAPBS's builder and NetworKit's reader each exceed 14 GiB. The spike runs all four kernels from either encoding. Its PageRank takes 38.6–44.3 s cold in input order, within PLAN's "≤ 60 s on 16 GB".

## Recommendations for M0-41

| Setting | Recommendation | Why |
| :--- | :--- | :--- |
| `topology_encoding` default | `fixed` | In memory, packed costs 1.3–3.9× on PageRank, BFS, and WCC for a 28–40% size saving (findings 1, 8). Fixed matches GAPBS's format, the target the kernels are measured against (finding 7) |
| `topology_encoding: packed` | Keep as an option for graphs whose topology approaches `memory_limit` | There it costs 0.94–1.26× of fixed, and once 0.68× (finding 4). It is the only encoding with margin under the Twitter-2010 size target (finding 9) |
| Decoded cache | On by default for iterative algorithms over packed partitions, when the decoded size fits within `memory_limit`; never for single traversals | It brings PageRank to 1.14–1.19× of fixed (finding 2). On LJ, decoding one partition (0.17 s) costs four times a whole BFS (0.04 s) |
| `reorder` default | `none` | Degree order costs up to 3.6× through morsel imbalance; BFS order gains ≤ 18% in one case, is mixed elsewhere, and doesn't help compression (findings 5, 6, 8) |

To revisit:

- Measure degree order again after M0-22's degree-aware splitting. Finding 5 is a scheduling result.
- Measure packed again if its blocks get narrower. Patched frame-of-reference, a separate width for list-start entries, or per-node blocks above a degree threshold would make block width track the gaps rather than the IDs. That changes both the size saving and the BFS overhead (finding 1).
- PLAN should state the Twitter-2010 size target in GiB or GB (finding 9).
- M0-36 measures `pread` against `mmap` on the same scenarios' builds.

## Reproducing

```console
$ cargo build --release --manifest-path spikes/csr/Cargo.toml
$ HOPGRAPH_DATA=bench/data bench/run --list | grep '^csr-'     # each scenario's artifact names its build command
$ HOPGRAPH_DATA=bench/data bench/run --suite topology-study --wait-idle 30
```

The CSR builds need about 62 GiB under `$HOPGRAPH_DATA/csr`, 57 GiB of it for Twitter-2010 (every order keeps both encodings). A missing build fails its scenario with the command that makes it. Twitter-2010's build runs out of core with `--tmp`.
