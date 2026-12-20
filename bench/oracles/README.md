# Cypher result oracles (M0-33)

[#25](https://github.com/jasonsgraham/hopgraph/issues/25). These are queries with known answers on shared data. They support M3's acceptance: "Results match … Kùzu 0.11.3 oracles for shared graph queries over the same data", and "Shared queries over the imported LDBC SNB SF1 export return the same results in Kùzu 0.11.3 and HopGraph" (PLAN.md). The openCypher TCK subset covers the language; these cover realistic multi-hop plans on a real schema.

## `ldbc-sf1/`: 33 queries on LDBC SNB SF1

**Data.** The data is the pinned Kùzu 0.11.3 export of LDBC SNB Interactive SF1, `ldbc-snb-sf1/kuzu-export-parquet` ([datasets](../datasets/README.md)). It is the directory HopGraph imports in M1 (`EXPORT DATABASE` import, architecture §2.2), so the queries use that schema's names. Kùzu's LDBC schema has one relationship table per endpoint pair (`Post_hasCreator`, `Comment_hasCreator`, `replyOf_Post`, `replyOf_Comment`, …). Dates are epoch milliseconds (`INT64`).

**Queries.** One `.cypher` file per query, with fixed parameters:

- Person 1949 (Rahul Sharma, 44 friends).
- Post 1786708994305 and comment 1348298.
- Person 1885, at knows-distance 4, for the path queries.

| Files | What they cover |
| :--- | :--- |
| `is1` … `is7` | The LDBC Interactive short reads. IS2 uses comments only, since a total order across `UNION` needs a subquery |
| `ic01` … `ic14` | The LDBC Interactive complex reads, adapted to this schema and to the 0.1 surface: posts or comments where the original unions both; IC1 and IC13 use Kùzu's `* SHORTEST`; IC14 counts `* ALL SHORTEST` paths instead of weighting them; IC12 returns a tag count instead of the tag list |
| `c01` … `c12` | The 0.1 language surface LDBC doesn't reach: `OPTIONAL MATCH` with NULLs, `UNION` and `UNION ALL`, `UNWIND` with `all` / `any` / `none` / `single`, `EXISTS { }`, undirected variable-length patterns, shortest-path distances, temporal functions on epoch dates, string functions with `CASE` and `SKIP`, grouped aggregates, a cyclic pattern, and relationship-type alternation |

Every query orders its rows totally, with an id as the last key, so results compare row by row. The two `UNION` queries have no defined order; their files carry `// unordered`, and both sides are sorted before comparing. Floats compare with a relative tolerance of 1e-9, because aggregation order varies.

**Expected results** are in `ldbc-sf1/expected/<query>.json`: column names and rows. Temporal values are ISO strings and decimals are numbers. Kùzu 0.11.3 wrote them, and LadybugDB 0.24.0 cross-checked them. The engines disagreed on two queries, and in both Kùzu is wrong. Those two expected files hold the verified answer, which is LadybugDB's:

| Query | Kùzu 0.11.3's answer | Why it is wrong |
| :--- | :--- | :--- |
| `c10-aggregates` | `sum`, `avg`, `min`, and `max` are all NULL | In a grouped `RETURN`, an aggregate placed after `count(DISTINCT …)` comes back NULL. Moving `count(DISTINCT …)` last, or dropping `DISTINCT`, returns the right values (261 friendships in Kabul) |
| `ic10-friend-recommendation` | every score ≤ 0 | The same defect: the second `count(DISTINCT …)` in a grouped `WITH` is wrong. For person 21990232557970, both engines count 3 posts, 3 of them on the person's interests, when the aggregates are written separately, so the score is 2·3 − 3 = 3. Kùzu reports 0 |

The `*-oracle-ldbc-snb-sf1` scenarios check this: LadybugDB must match all 33 queries, and Kùzu must differ on exactly these two.

**Not covered here.** Kùzu 0.11.3 has no list comprehensions (`[x IN l WHERE … | …]`), no `stdev`, and no `percentileCont` / `percentileDisc`. Those parts of the 0.1 surface (architecture §3.1) get their oracles from the openCypher TCK subset (M3), not from Kùzu.

```console
$ bench/.venv/bin/python bench/baselines/kuzu_run.py --engine ladybug oracle \
    --export bench/data/ldbc-snb-sf1/kuzu-export-parquet --queries bench/oracles/ldbc-sf1 --work "$(mktemp -d)"
$ bench/run ladybug-oracle-ldbc-snb-sf1 kuzu-oracle-ldbc-snb-sf1     # the same, recorded with per-query times
```

`--write-expected` rewrites the expected files from the engine that runs. If you do that with Kùzu, put the two corrected files above back.
