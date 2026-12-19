#!/usr/bin/env python3
"""DuckDB and DuckPGQ baselines (M0-30): Parquet scans and aggregations, and k-hop counts.

    duckdb_run.py parquet --query filter-agg-10pct --file nodes.parquet [--threads 8]
    duckdb_run.py khop --engine sql|pgq --hops 2 --edges soc-LiveJournal1.el [--seeds 1000 | --top]
    duckdb_run.py --version

Runs under bench/.venv (bench/baselines/requirements.txt) and checks that DuckDB and DuckPGQ are
the pinned versions. `parquet` runs one query on the file itself (`read_parquet`), as a user
querying an attached file would. `khop` loads the edge list into an in-memory table sorted by
`src` (`load_s`), then runs one count query per seed, one at a time, each with every thread.
"""

from __future__ import annotations

__lazy_modules__ = ["argparse", "common", "pathlib", "sys", "time"]

import argparse
import sys
import time
from pathlib import Path

import duckdb  # eager: every command needs it

import common

DUCKDB_VERSION = "2.0.1"
# DuckPGQ has no releases: the community repository serves one build per DuckDB version, and its
# `extension_version` is the commit it was built from.
DUCKPGQ_VERSION = "7e300af593"

# Every query returns a column `c`, a count, so its answer can be checked exactly: sums of
# doubles may differ in the last digits between runs, counts don't.
QUERIES = {
    "scan": "SELECT count(*) AS c, sum(score), avg(rating), min(created), max(created) FROM {f}",
    "groupby-label": "SELECT label, count(*) AS c, avg(score) FROM {f} GROUP BY label ORDER BY label",
    "groupby-community": (
        "SELECT community, count(*) AS c, avg(score) FROM {f} GROUP BY community ORDER BY c DESC, community LIMIT 10"
    ),
    "filter-agg-1pct": (
        "SELECT label, count(*) AS c, avg(rating), max(created) FROM {f} WHERE score < 0.01 GROUP BY label ORDER BY label"
    ),
    "filter-agg-10pct": (
        "SELECT label, count(*) AS c, avg(rating), max(created) FROM {f} WHERE score < 0.1 GROUP BY label ORDER BY label"
    ),
    "filter-agg-50pct": (
        "SELECT label, count(*) AS c, avg(rating), max(created) FROM {f} WHERE score < 0.5 GROUP BY label ORDER BY label"
    ),
    "filter-agg-string": (
        "SELECT country, count(*) AS c, avg(score) FROM {f} WHERE label = 'Organization' AND active "
        "GROUP BY country ORDER BY c DESC, country LIMIT 10"
    ),
    "filter-agg-id-range": (
        "SELECT label, count(*) AS c, avg(score) FROM {f} WHERE id BETWEEN 50000000 AND 50999999 "
        "GROUP BY label ORDER BY label"
    ),
}

# k-hop counts (walks, as in Cypher's `count(*)` over a fixed-length pattern without path
# variables) from seed `$1`.
SQL_KHOP = {
    1: "SELECT count(*) FROM e WHERE src = $1",
    2: "SELECT count(*) FROM e e1 JOIN e e2 ON e1.dst = e2.src WHERE e1.src = $1",
    3: "SELECT count(*) FROM e e1 JOIN e e2 ON e1.dst = e2.src JOIN e e3 ON e2.dst = e3.src WHERE e1.src = $1",
}
PGQ_KHOP = {
    1: "FROM GRAPH_TABLE (g MATCH (a:v)-[k1:knows]->(b:v) WHERE a.id = $1 COLUMNS (b.id)) SELECT count(*)",
    2: "FROM GRAPH_TABLE (g MATCH (a:v)-[k1:knows]->(b:v)-[k2:knows]->(c:v) WHERE a.id = $1 COLUMNS (c.id)) "
    "SELECT count(*)",
    3: "FROM GRAPH_TABLE (g MATCH (a:v)-[k1:knows]->(b:v)-[k2:knows]->(c:v)-[k3:knows]->(d:v) WHERE a.id = $1 "
    "COLUMNS (d.id)) SELECT count(*)",
}


def connect(threads: int, pgq: bool = False) -> duckdb.DuckDBPyConnection:
    if duckdb.__version__ != DUCKDB_VERSION:
        sys.exit(f"duckdb {duckdb.__version__} is installed; the baselines are pinned to {DUCKDB_VERSION}")
    # Extensions live in the venv, not in ~/.duckdb, so the pinned build is the one loaded.
    con = duckdb.connect(config={"extension_directory": str(Path(sys.prefix) / "duckdb-extensions")})
    con.execute(f"SET threads = {threads}")
    if pgq:
        con.execute("INSTALL duckpgq FROM community")  # a no-op once installed
        con.execute("LOAD duckpgq")
        (version,) = con.execute(
            "SELECT extension_version FROM duckdb_extensions() WHERE extension_name = 'duckpgq'"
        ).fetchone()
        if version != DUCKPGQ_VERSION:
            sys.exit(f"duckpgq {version} is installed; the baselines are pinned to {DUCKPGQ_VERSION}")
        con.execute("SET active_grammar_extensions = ['duckpgq']")  # SQL/PGQ syntax, per connection
    return con


def run_parquet(a: argparse.Namespace) -> None:
    con = connect(a.threads)
    path = Path(a.file).resolve().as_posix().replace("'", "''")
    sql = QUERIES[a.query].format(f=f"read_parquet('{path}')")
    t = time.perf_counter()
    cur = con.execute(sql)
    rows = cur.fetchall()
    kernel_s = time.perf_counter() - t
    c = [d[0] for d in cur.description].index("c")
    common.emit("duckdb", a.query, 0.0, kernel_s, {"rows": len(rows), "count": sum(r[c] for r in rows)})


def splitmix_seeds(pool: list[int], n: int, seed: int) -> list[int]:
    """The factorized spike's seed sequence (spikes/factorized, `seeds`), so both measure the same
    queries: splitmix64 from `seed`, each draw indexing `pool` (with replacement)."""
    mask = (1 << 64) - 1
    x, out = seed, []
    for _ in range(n):
        x = (x + 0x9E3779B97F4A7C15) & mask
        z = ((x ^ (x >> 31)) * 0xBF58476D1CE4E5B9) & mask
        out.append(pool[(z ^ (z >> 29)) % len(pool)])
    return out


def percentile(sorted_ms: list[float], p: float) -> float:
    """Nearest rank, as in the factorized spike."""
    rank = -(-p * len(sorted_ms) // 100)
    return sorted_ms[min(max(int(rank), 1), len(sorted_ms)) - 1]


def run_khop(a: argparse.Namespace) -> None:
    pgq = a.engine == "pgq"
    con = connect(a.threads, pgq)
    path = Path(a.edges).resolve().as_posix().replace("'", "''")
    t = time.perf_counter()
    # Sorted by src: zone maps then prune row groups for `src = seed`, and DuckDB's join filter
    # pushdown prunes the probe side of each hop the same way.
    con.execute(
        f"CREATE TABLE e AS SELECT * FROM read_csv('{path}', delim = '\t', header = false, "
        "columns = {'src': 'UINTEGER', 'dst': 'UINTEGER'}) ORDER BY src, dst"
    )
    (nodes,) = con.execute("SELECT greatest(max(src), max(dst)) + 1 FROM e").fetchone()
    if pgq:
        con.execute(f"CREATE TABLE v AS SELECT range::UINTEGER AS id FROM range({nodes})")
        con.execute(
            "CREATE PROPERTY GRAPH g VERTEX TABLES (v) EDGE TABLES "
            "(e SOURCE KEY (src) REFERENCES v (id) DESTINATION KEY (dst) REFERENCES v (id) LABEL knows)"
        )
    load_s = time.perf_counter() - t

    con.execute(
        f"CREATE TEMP TABLE deg AS SELECT r.range::UINTEGER AS id, coalesce(d.k, 0) AS k FROM range({nodes}) r "
        "LEFT JOIN (SELECT src, count(*) AS k FROM e GROUP BY src) d ON d.src = r.range"
    )
    if a.top:
        # The highest out-degree node (smallest id on ties), queried `--repeat` times.
        (node, degree) = con.execute("SELECT id, k FROM deg ORDER BY k DESC, id LIMIT 1").fetchone()
        seeds = [node] * a.repeat
    else:
        # Seeds of median out-degree: the element at rank nodes / 2 of the sorted degrees, as the
        # spike's select_nth_unstable(nodes / 2).
        (degree,) = con.execute(f"SELECT k FROM deg ORDER BY k LIMIT 1 OFFSET {nodes // 2}").fetchone()
        pool = [r[0] for r in con.execute(f"SELECT id FROM deg WHERE k = {degree} ORDER BY id").fetchall()]
        seeds = splitmix_seeds(pool, a.seeds, common.SEED)
    con.execute("DROP TABLE deg")

    sql = (PGQ_KHOP if pgq else SQL_KHOP)[a.hops]
    con.execute(sql, [seeds[0]]).fetchone()  # unmeasured: the first query pays one-time setup
    ms, walks = [], []
    for s in seeds:
        t = time.perf_counter()
        (count,) = con.execute(sql, [s]).fetchone()
        ms.append((time.perf_counter() - t) * 1e3)
        walks.append(count)
    kernel_s = sum(ms) / 1e3
    ms.sort()
    result = {
        "queries": len(seeds), "seed_degree": degree, "walks": sum(walks), "first": walks[0],
        "p50_ms": percentile(ms, 50), "p95_ms": percentile(ms, 95), "p99_ms": percentile(ms, 99), "max_ms": ms[-1],
    }
    common.emit("duckpgq" if pgq else "duckdb", f"khop{a.hops}", load_s, kernel_s, result)


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--version", action="store_true", help="print the pinned DuckDB and DuckPGQ versions and exit")
    sub = p.add_subparsers(dest="command")
    q = sub.add_parser("parquet", help="one query on a Parquet file")
    q.add_argument("--query", required=True, choices=sorted(QUERIES))
    q.add_argument("--file", required=True)
    q.add_argument("--threads", type=int, default=8)
    k = sub.add_parser("khop", help="k-hop counts from seeds")
    k.add_argument("--engine", required=True, choices=["sql", "pgq"])
    k.add_argument("--hops", type=int, required=True, choices=sorted(SQL_KHOP))
    k.add_argument("--edges", required=True, help="tab-separated src dst edge list without comments (.el)")
    k.add_argument("--seeds", type=int, default=1000, help="median out-degree seeds")
    k.add_argument("--top", action="store_true", help="query the highest out-degree node instead")
    k.add_argument("--repeat", type=int, default=10, help="queries from the --top node")
    k.add_argument("--threads", type=int, default=8)
    a = p.parse_args()
    if a.version:
        con = connect(1, pgq=True)
        print(f"duckdb {duckdb.__version__} duckpgq {DUCKPGQ_VERSION}")
        con.close()
    elif a.command == "parquet":
        run_parquet(a)
    elif a.command == "khop":
        run_khop(a)
    else:
        p.error("a command is required")


if __name__ == "__main__":
    main()
