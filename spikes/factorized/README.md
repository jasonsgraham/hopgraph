# Spike: factorized representation (M0-37)

[#29](https://github.com/jasonsgraham/hopgraph/issues/29). This spike fixes the layout of factorized batches (architecture §3.7) and the rules for when an operator may keep them factorized and when it must flatten. It measures factorized against flat on 2-hop aggregates through Twitter-2010 supernodes, and on smaller patterns as a check for overhead. It is input to M0-41 ("Factorized vector representation"). Per [spikes/README.md](../README.md), the code is not carried into `crates/` unless a decision record says so.

It reads the M0-20 CSR builds (`$HOPGRAPH_DATA/csr/<graph>/none`, fixed-width encoding) through its own mmap reader ([`csr.rs`](src/csr.rs)).

## Layout

[`fact.rs`](src/fact.rs). A batch is a tree of **groups**:

| Part | Representation | Created by |
| :--- | :--- | :--- |
| Root group | One row per bound value: a morsel of up to 2,048 source nodes, or one supernode | `Scan`, `IdLookup` |
| Child group | A parent pointer. Each parent row owns a contiguous run of child rows, so the parent's columns are never repeated per child row | `Expand` |
| Implicit run | Nothing stored: the rows of a parent row with value `v` are `v`'s CSR lists in the expanded directions, read in place | `Expand` over fixed-width partitions with no filter on the new variable |
| Explicit run | `values` plus `offsets` per parent row (rows of parent row `p` are `values[offsets[p]..offsets[p+1]]`). Values are **borrowed** when they are one list's contiguous slice, **owned** after a filter | `Filter`; a supernode morsel |
| Supernode morsel | A supernode's list split into slices of 2,048 entries; each slice is the borrowed explicit child of a one-row root, run as its own batch on its own core | Degree-aware splitting (architecture §3.3) |

Implicit groups have no row index, so explicit runs can only hang below indexed groups. Filtering a group below an implicit one first makes the implicit ancestor explicit.

The spike reads fixed-width lists only. With the packed encoding (M0-35), an implicit run would point at a decoded block buffer per morsel rather than at the mapped file. The rules don't change.

## Rules

| # | Operation | Rule | Measured by |
| :--- | :--- | :--- | :--- |
| R1 | `count(*)`, and the row count behind any decomposable aggregate | Multiplicity of a row = product over its child groups of the sum of their rows' multiplicities. An implicit leaf's sum is a degree, read from the offsets, so **leaf lists are never read** | count2, count2in, count3, star |
| R2 | `sum`, `min`, `max`, `count(DISTINCT x)`, group-by on one variable | Walk to the variable's group carrying a weight, the product of sibling branches' sums. Feed `(values, weight)` runs to the aggregate. A leaf arrives as whole CSR lists, so the aggregate's inner loop runs over slices. No flattening | sum2, distinct2, topk2 |
| R3 | Filter on one variable | Evaluated on that group only; the group becomes explicit and owned, and its descendants stay implicit | filter2 |
| R4 | Relationship uniqueness between adjacent hops (`r1 <> r2`) | Stays factorized: each row of the middle group loses exactly the rows that reuse its own edge, found by binary search in its sorted lists. Exact without parallel edges; with them, the same rule needs edge IDs | count2unique |
| R5 | Predicates or group-by keys on two variables of one root-to-leaf path | Evaluate at the deeper group, with the ancestor's value carried down the walk, as R2 carries weights. Not implemented here | — |
| R6 | Predicates or keys across sibling branches, `ORDER BY` across groups, results | `Flatten`, which enumerates rows lazily in pattern order. A `LIMIT` above it stops enumeration | limit2 |
| R7 | Any operator that has not been made factorized | `Flatten` first. It is always correct, so operators can adopt factorized input one at a time (PLAN's mitigation for this risk) | — |

## Verification

`cargo test --release` (CI: Linux x86-64 and macOS arm64) builds a random directed graph with a 3,000-neighbor hub (two morsels), self-loops, and reciprocal edges. It checks both modes against a naive enumeration of every row. That covers 7 hop shapes (`out`, `in`, `both`, up to 3 hops) × 5 aggregates × plain, unique, star, and filtered patterns × 4 sources, more than 150 cases. Every recorded scenario also checks its result. Both modes agree on all of them.

The **flat baseline** ([`flat.rs`](src/flat.rs)) is a fair vectorized engine:

- chunks of 2,048 rows with one column per variable, reused;
- filters pushed down to the hop they constrain;
- the last hop copies each neighbor list into the chunk in bulk and broadcasts the bound prefix;
- the same morsel split and per-morsel aggregate state as the factorized mode.

An earlier row-at-a-time version was 10× slower on count2. The numbers below are against the vectorized one.

## Measurements

`ref-mac` (M2, 8 threads), warm, 5 repetitions, recorded 2026-12-14. Scenarios are `bench/scenarios/fz-*.toml` (suite `factorized-study`), and the history is in `bench/results/history/ref-mac.jsonl`. Medians are shown; the largest relative MAD was 9.4%.

**Supernodes, Twitter-2010.** Sources are the highest out-degree node (2,997,469 follows, node 23934132) and the highest in-degree node (770,155 followers, node 21513299). `followers` is a node's in-degree.

| Query | Flat rows | Factorized ms | Flat ms | Flat / factorized |
| :--- | ---: | ---: | ---: | ---: |
| count2: `(a)-[:F]->(b)-[:F]->(c)` `count(*)` | 283,355,599 | 6.3 | 125.0 | 20× |
| count2in: `(a)<-[:F]-(b)<-[:F]-(c)` `count(*)`, in-degree hub | 181,879,978 | 2.8 | 89.7 | 32× |
| filter2: count2 with `b.followers < 10000` | 266,069,423 | 13.2 | 125.3 | 9.5× |
| sum2: `sum(c.followers)` | 283,355,599 | 626.3 | 644.0 | 1.03× |
| distinct2: `count(DISTINCT c)` (22,244,464) | 283,355,599 | 415.5 | 501.0 | 1.21× |
| topk2: `c, count(*)` top 10 | 283,355,599 | 1,253.4 | 1,342.6 | 1.07× |
| limit2: `RETURN a, b, c LIMIT 1000` | 1,000 | 0.045 | 0.077 | 1.7× |
| count3: 3-hop `count(*)` | 2,545,103,274,426 | 1,264.7 | ≈ 1,120,000 (projected) | ≈ 900× |
| star: `(b)<-[:F]-(a)-[:F]->(c)` `count(*)` | 8,984,820,405,961 | 1.6 | ≈ 1,780,000 (projected) | ≈ 10⁶× |

The flat count3 and star numbers are projections at the flat engine's measured throughput for the same shape: 2.27 billion rows/s for paths (count2), and 5.04 billion rows/s for stars (the LiveJournal star). Running them would take 19 and 30 minutes.

**Smaller patterns, soc-LiveJournal1.** The relationship-unique and star patterns start from the highest total-degree node (22,889 neighbors in `out` ∪ `in`, node 10009). The seed patterns are 1,000 independent queries from seeds of median out-degree (4), run 8 at a time.

| Query | Flat rows | Factorized | Flat |
| :--- | ---: | ---: | ---: |
| count2unique: `(a)-[r1]-(b)-[r2]-(c)`, `r1 <> r2`, `count(*)` | 1,949,534 | 1.87 ms | 6.20 ms |
| star: `(b)-[]-(a)-[]-(c)` `count(*)` | 523,906,321 | 0.10 ms | 104.0 ms |
| 2-hop count, 1,000 seeds: p50 / p95 / p99 | 175,297 in total | 0.006 / 0.017 / 0.031 ms | 0.010 / 0.023 / 0.048 ms |
| 3-hop count, 1,000 seeds: p50 / p95 / p99 | 14,287,738 in total | 0.012 / 0.035 / 0.063 ms | 0.028 / 0.230 / 0.792 ms |

## Findings for M0-41

1. **Factorization wins when the answer doesn't need the leaf values.** Counts, filters on inner variables, stars, and deeper paths (R1, R3, R4) run 3–1,000× faster on measured shapes. They also stay bounded where flat output is impossible: 2.5 and 9.0 trillion rows took 1.3 s and 1.6 ms. PLAN's "2-hop count from the highest-degree node (factorized) ≤ 500 ms" takes 6.3 ms in this prototype, from the highest out-degree node.
2. **Factorization does not win when every leaf value is read.** `sum`, `count(DISTINCT)`, and top-k over the last variable run within 3–21% of the vectorized flat engine. Both are bound by random access to per-value state: follower counts, a bitset, a counter array. Factorization only saves writing the prefix columns. Fast leaf aggregation is therefore a kernel question (vectorized gathers, partitioned counters), not a representation question.
3. **There is no overhead on small results.** On median-degree seeds the factorized 2-hop p95 is lower than flat (0.017 vs 0.023 ms), and the 3-hop p95 is 6.6× lower. `Flatten` with `LIMIT` costs nothing extra (0.045 ms for 1,000 rows).
4. **Implicit runs are the important part of the layout.** Making `Expand` free and counting with degrees (R1) is where the large factors come from. Explicit runs are needed only after filters and for supernode morsels, and the morsel slices stay borrowed, so the spike copies list data only for filtered groups.

**Recommendation:** adopt the group-tree layout above, with implicit and explicit runs, and rules R1–R7 as the rule set M3's operators implement. Count and filter paths come first (R1, R3, R4), since that is where the measured gains are. Sum, distinct, and top-k can take flattened or weighted input with little difference. Rule R5 and multi-hop relationship uniqueness are designed but not measured.

## Use

```console
$ cargo build --release --manifest-path spikes/factorized/Cargo.toml
$ B=spikes/factorized/target/release/factorized-spike G=$HOPGRAPH_DATA/csr/twitter-2010/none
$ $B query --graph $G --hops out,out --agg count --mode factorized          # from the highest out-degree node
$ $B query --graph $G --hops out,out --agg topk --b-followers-below 10000 --mode flat
$ $B query --graph $G --hops in,in --source in-hub --mode factorized
$ $B seeds --graph $HOPGRAPH_DATA/csr/soc-LiveJournal1/none --hops out,out,out --seeds 1000 --mode factorized
$ HOPGRAPH_DATA=bench/data bench/run --suite factorized-study               # about 20 minutes
```

Hops are `out`, `in`, or `both`. Aggregates are `count`, `sum` (of the last variable's followers), `distinct`, `topk`, and `limit:N`. Patterns can add `--unique` (2-hop counts), `--star`, or `--b-followers-below T`. Each run prints a JSON report and writes its timings and results to `$HOPGRAPH_BENCH_METRICS` under the harness.
