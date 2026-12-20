#!/usr/bin/env python3
"""Kùzu 0.11.3 and LadybugDB baselines (M0-33): ingest, k-hop, cyclic patterns, the UNWIND + MERGE
write path, and the Cypher oracle set.

    kuzu_run.py --engine kuzu|ladybug ingest --edges FILE --nodes N --work DIR
    kuzu_run.py --engine E khop --pattern 2hop|triangle [--top] --edges FILE --nodes N --work DIR
    kuzu_run.py --engine E triangles --edges FILE --nodes N --work DIR
    kuzu_run.py --engine E merge --edges FILE --rows 1000000 --batch 10000 --work DIR
    kuzu_run.py --engine E oracle --export DIR --queries DIR --work DIR [--write-expected]
    kuzu_run.py --engine E --version

Runs under bench/.venv (bench/baselines/requirements.txt). The two engines can't share a process
(their Python modules register the same native types), so --engine imports only one.
"""

from __future__ import annotations

__lazy_modules__ = ["argparse", "common", "datetime", "decimal", "importlib", "json", "math", "pathlib", "time", "typing", "uuid"]

import argparse
import datetime
import decimal
import importlib
import json
import math
import sys
import time
import uuid
from pathlib import Path
from typing import Any

import common

VERSIONS = {"kuzu": "0.11.3", "ladybug": "0.24.0"}


def engine(name: str) -> Any:
    module = importlib.import_module(name)
    if module.__version__ != VERSIONS[name]:
        sys.exit(f"{name} {module.__version__} is installed; the baselines are pinned to {VERSIONS[name]}")
    return module


def open_db(e: Any, work: Path, threads: int) -> tuple[Any, Any]:
    db = e.Database(str(work / "db"))  # default buffer pool: 80% of RAM, as a user gets it
    return db, e.Connection(db, num_threads=threads)


def rows(result: Any) -> list[list[Any]]:
    out = []
    while result.has_next():
        out.append(result.get_next())
    return out


def scalar(conn: Any, query: str, params: dict | None = None) -> Any:
    return rows(conn.execute(query, params or {}))[0][0]


# --- ingest ------------------------------------------------------------------------------------


def ingest(conn: Any, work: Path, edges: Path, nodes: int, delim: str) -> dict[str, float]:
    """Schema DDL (untimed, as the target says), then the timed part: write the node-id file, COPY
    the node table from it, and COPY the relationship table from the edge list."""
    conn.execute("CREATE NODE TABLE N(id INT64, PRIMARY KEY(id))")
    conn.execute("CREATE REL TABLE R(FROM N TO N)")
    t0 = time.perf_counter()
    node_file = work / "nodes.csv"
    with open(node_file, "w", encoding="ascii") as f:
        f.writelines(f"{i}\n" for i in range(nodes))
    t1 = time.perf_counter()
    conn.execute(f"COPY N FROM '{node_file.as_posix()}' (HEADER=false)")
    t2 = time.perf_counter()
    conn.execute(f"COPY R FROM '{edges.as_posix()}' (FILE_FORMAT='csv', HEADER=false, DELIM='{delim}')")
    t3 = time.perf_counter()
    return {"node_file_s": t1 - t0, "node_copy_s": t2 - t1, "rel_copy_s": t3 - t2, "ingest_s": t3 - t0}


def delimiter(path: Path) -> str:
    with open(path, encoding="ascii", errors="replace") as f:
        return "\t" if "\t" in f.readline() else " "


def build(e: Any, a: argparse.Namespace) -> tuple[Any, Any, dict[str, float]]:
    work = Path(a.work).resolve()
    edges = Path(a.edges).resolve()
    db, conn = open_db(e, work, a.threads)
    times = ingest(conn, work, edges, a.nodes, delimiter(edges))
    return db, conn, times


def du(path: Path) -> int:
    return sum(p.stat().st_size for p in path.rglob("*") if p.is_file()) if path.is_dir() else path.stat().st_size


def run_ingest(e: Any, a: argparse.Namespace) -> None:
    db, conn, times = build(e, a)
    nodes = scalar(conn, "MATCH (n:N) RETURN count(n)")
    edges = scalar(conn, "MATCH ()-[r:R]->() RETURN count(r)")
    conn.close()
    db.close()
    work = Path(a.work).resolve()
    result = times | {"nodes": nodes, "edges": edges, "db_bytes": du(work / "db")}
    common.emit(a.engine, "ingest", 0.0, times["ingest_s"], result)


# --- k-hop and cyclic patterns -----------------------------------------------------------------

PATTERNS = {
    "1hop": "MATCH (a:N {id: $s})-[:R]->(b:N) RETURN count(*)",
    "2hop": "MATCH (a:N {id: $s})-[:R]->(b:N)-[:R]->(c:N) RETURN count(*)",
    "3hop": "MATCH (a:N {id: $s})-[:R]->(b:N)-[:R]->(c:N)-[:R]->(d:N) RETURN count(*)",
    "triangle": "MATCH (a:N {id: $s})-[:R]->(b:N)-[:R]->(c:N)-[:R]->(a) RETURN count(*)",  # directed 3-cycles through a
}


def run_khop(e: Any, a: argparse.Namespace) -> None:
    db, conn, times = build(e, a)
    degrees = [0] * a.nodes
    for node, degree in rows(conn.execute("MATCH (a:N)-[:R]->() RETURN a.id, count(*)")):
        degrees[node] = degree
    if a.top:
        node, degree = common.top_node(degrees)
        seeds = [node] * a.repeat
    else:
        degree, seeds = common.median_degree_seeds(degrees, a.seeds, common.SEED)
    statement = conn.prepare(PATTERNS[a.pattern])
    rows(conn.execute(statement, {"s": seeds[0]}))  # unmeasured: the first query pays one-time setup
    ms, walks = [], []
    for s in seeds:
        t = time.perf_counter()
        (count,) = rows(conn.execute(statement, {"s": s}))[0]
        ms.append((time.perf_counter() - t) * 1e3)
        walks.append(count)
    conn.close()
    db.close()
    ms.sort()
    result = {
        "queries": len(seeds), "seed_degree": degree, "walks": sum(walks), "first": walks[0],
        "p50_ms": common.percentile(ms, 50), "p95_ms": common.percentile(ms, 95), "p99_ms": common.percentile(ms, 99),
        "max_ms": ms[-1],
    }
    common.emit(a.engine, a.pattern, times["ingest_s"], sum(ms) / 1e3, result)


def run_triangles(e: Any, a: argparse.Namespace) -> None:
    """Directed 3-cycles through a Cypher pattern; each cycle counts once per rotation (3 times)."""
    db, conn, times = build(e, a)
    t = time.perf_counter()
    count = scalar(conn, "MATCH (a:N)-[:R]->(b:N)-[:R]->(c:N)-[:R]->(a) RETURN count(*)")
    kernel_s = time.perf_counter() - t
    conn.close()
    db.close()
    common.emit(a.engine, "triangles", times["ingest_s"], kernel_s, {"matches": count})


# --- UNWIND + MERGE write path -----------------------------------------------------------------

MERGE = "UNWIND $rows AS r MERGE (a:N {id: r.s}) MERGE (b:N {id: r.d}) MERGE (a)-[:R]->(b)"


def run_merge(e: Any, a: argparse.Namespace) -> None:
    """Two passes over the first --rows edges in batches of --batch: the first creates (nodes and
    relationships are new unless repeated), the second matches everything."""
    batch: list[dict[str, int]] = []
    batches: list[list[dict[str, int]]] = []
    with open(a.edges, encoding="ascii") as f:
        for _, line in zip(range(a.rows), f):
            s, d = line.split()
            batch.append({"s": int(s), "d": int(d)})
            if len(batch) == a.batch:
                batches.append(batch)
                batch = []
    if batch:
        batches.append(batch)
    db, conn = open_db(e, Path(a.work).resolve(), a.threads)
    conn.execute("CREATE NODE TABLE N(id INT64, PRIMARY KEY(id))")  # the primary key is the uniqueness index
    conn.execute("CREATE REL TABLE R(FROM N TO N)")
    statement = conn.prepare(MERGE)
    result: dict[str, float] = {"rows": sum(len(b) for b in batches), "batch": a.batch}
    total = 0.0
    for name in ("create", "match"):
        ms = []
        for b in batches:
            t = time.perf_counter()
            conn.execute(statement, {"rows": b})
            ms.append((time.perf_counter() - t) * 1e3)
        seconds = sum(ms) / 1e3
        total += seconds
        ms.sort()
        result |= {
            f"{name}_s": seconds, f"{name}_rows_per_s": result["rows"] / seconds,
            f"{name}_p50_ms": common.percentile(ms, 50), f"{name}_p95_ms": common.percentile(ms, 95),
        }
    # MERGE must leave exactly one relationship per distinct input pair after both passes.
    distinct = len({(r["s"], r["d"]) for b in batches for r in b})
    edges = scalar(conn, "MATCH ()-[r:R]->() RETURN count(r)")
    result |= {
        "nodes": scalar(conn, "MATCH (n:N) RETURN count(n)"), "edges": edges, "distinct_pairs": distinct,
        "extra_edges": edges - distinct,
    }
    conn.close()
    db.close()
    common.emit(a.engine, "merge", 0.0, total, result)


# --- oracle query set --------------------------------------------------------------------------


def plain(value: Any) -> Any:
    """A query result value as JSON: temporal values as ISO strings, decimals as numbers, UUIDs as strings."""
    if isinstance(value, (datetime.datetime, datetime.date, datetime.time)):
        return value.isoformat()
    if isinstance(value, datetime.timedelta):
        return value.total_seconds()
    if isinstance(value, decimal.Decimal):  # Kùzu sums INT64 into INT128, which Python receives as Decimal
        return int(value) if value == value.to_integral_value() else float(value)
    if isinstance(value, uuid.UUID):
        return str(value)
    if isinstance(value, float) and not math.isfinite(value):
        return str(value)
    if isinstance(value, (list, tuple)):
        return [plain(v) for v in value]
    if isinstance(value, dict):
        return {k: plain(v) for k, v in value.items()}
    return value


def same(x: Any, y: Any) -> bool:
    """Equal, with floats compared to a relative tolerance of 1e-9 (aggregation order differs)."""
    if isinstance(x, float) or isinstance(y, float):
        return isinstance(x, (int, float)) and isinstance(y, (int, float)) and math.isclose(x, y, rel_tol=1e-9, abs_tol=1e-12)
    if isinstance(x, list) and isinstance(y, list):
        return len(x) == len(y) and all(same(p, q) for p, q in zip(x, y))
    if isinstance(x, dict) and isinstance(y, dict):
        return x.keys() == y.keys() and all(same(x[k], y[k]) for k in x)
    return x == y


def run_oracle(e: Any, a: argparse.Namespace) -> None:
    """Imports the LDBC SNB SF1 export, runs every query in --queries, and compares each result with
    its expected file (or writes it with --write-expected)."""
    export = Path(a.export).resolve()
    queries = sorted(Path(a.queries).glob("*.cypher"))
    expected_dir = Path(a.queries) / "expected"
    db, conn = open_db(e, Path(a.work).resolve(), a.threads)
    t = time.perf_counter()
    conn.execute(f"IMPORT DATABASE '{export.as_posix()}'")
    load_s = time.perf_counter() - t
    report: dict[str, Any] = {}
    total = 0.0
    mismatches = []
    for q in queries:
        text = q.read_text(encoding="utf-8")
        t = time.perf_counter()
        result = conn.execute(text)
        got = {"columns": result.get_column_names(), "rows": plain(rows(result))}
        if "// unordered" in text:  # a result without a defined order (UNION) is compared as a multiset
            got["rows"].sort(key=lambda r: json.dumps(r, sort_keys=True))
        ms = (time.perf_counter() - t) * 1e3
        total += ms / 1e3
        report[f"{q.stem}_ms"] = ms
        path = expected_dir / f"{q.stem}.json"
        if a.write_expected:
            expected_dir.mkdir(exist_ok=True)
            path.write_text(json.dumps(got, indent=1, ensure_ascii=False) + "\n", encoding="utf-8")
        elif not path.exists() or not same(json.loads(path.read_text(encoding="utf-8")), got):
            mismatches.append(q.stem)
            print(f"oracle: {q.stem} differs from {path}", file=sys.stderr)
    conn.close()
    db.close()
    common.emit(a.engine, "oracle", load_s, total,
                report | {"queries": len(queries), "mismatches": len(mismatches), "differ": ",".join(mismatches)})


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--engine", required=True, choices=sorted(VERSIONS))
    p.add_argument("--version", action="store_true", help="print the engine's version and exit")
    p.add_argument("--threads", type=int, default=8)
    sub = p.add_subparsers(dest="command")
    graph = argparse.ArgumentParser(add_help=False)
    graph.add_argument("--edges", required=True, help="edge list without header: src dst, tab or space separated")
    graph.add_argument("--nodes", type=int, required=True, help="node count: ids are 0 .. nodes-1")
    graph.add_argument("--work", required=True, help="an empty directory for the database")
    sub.add_parser("ingest", parents=[graph], help="COPY the edge list")
    k = sub.add_parser("khop", parents=[graph], help="pattern counts (k-hop walks, 3-cycles) from seeds")
    k.add_argument("--pattern", required=True, choices=sorted(PATTERNS))
    k.add_argument("--seeds", type=int, default=1000)
    k.add_argument("--top", action="store_true", help="query the highest out-degree node instead")
    k.add_argument("--repeat", type=int, default=10)
    sub.add_parser("triangles", parents=[graph], help="directed 3-cycles through MATCH")
    m = sub.add_parser("merge", help="UNWIND + MERGE batches")
    m.add_argument("--edges", required=True)
    m.add_argument("--rows", type=int, default=1_000_000)
    m.add_argument("--batch", type=int, default=10_000)
    m.add_argument("--work", required=True)
    o = sub.add_parser("oracle", help="the Cypher oracle set on an imported export")
    o.add_argument("--export", required=True, help="an EXPORT DATABASE directory")
    o.add_argument("--queries", required=True, help="directory of *.cypher files, expected results in expected/")
    o.add_argument("--work", required=True)
    o.add_argument("--write-expected", action="store_true")
    a = p.parse_args()
    e = engine(a.engine)
    if a.version:
        print(f"{a.engine} {e.__version__}")
        return
    commands = {"ingest": run_ingest, "khop": run_khop, "triangles": run_triangles, "merge": run_merge, "oracle": run_oracle}
    if a.command not in commands:
        p.error("a command is required")
    commands[a.command](e, a)


if __name__ == "__main__":
    main()
