#!/usr/bin/env python3
"""Neo4j GDS Community Edition baseline (M0-32): one algorithm end to end from an edge list.

    gds_run.py --algo pagerank --edges soc-LiveJournal1.el --nodes 4847571 --work DIR
    gds_run.py --version

Runs under bench/.venv (bench/baselines/requirements.txt) against the Neo4j and GDS that
bench/baselines/install-neo4j installs. The pipeline a GDS user runs on an edge list, each step
timed: write the node-id file and bulk-import both files with `neo4j-admin database import full`
(`import_s`), start the server (`start_s`), project the graph into GDS (`project_s`), and run the
algorithm in `stats` mode (`kernel_s`). `e2e_s` is their sum. Everything lives under --work, a fresh
directory per run. Algorithms run at concurrency 4: the Community Edition cap.
"""

from __future__ import annotations

__lazy_modules__ = ["argparse", "common", "os", "signal", "socket", "subprocess", "time"]

import argparse
import os
import signal
import socket
import subprocess
import sys
import time
from pathlib import Path

import neo4j  # eager: every run needs it

import common

NEO4J = "2026.11.0"
GDS = "2026.11.0"
HOME = Path(__file__).resolve().parent / "neo4j-server" / f"neo4j-community-{NEO4J}"
CONCURRENCY = 4  # GDS Community Edition rejects anything higher
HEAP = "8g"  # initial = max, as Neo4j recommends; the projection of soc-LiveJournal1 needs far less
PAGECACHE = "3g"  # holds the whole imported store (about 2.4 GB for soc-LiveJournal1)

# Each algorithm: the projection it needs and its `stats` call. Louvain is defined on undirected
# graphs, so it gets the undirected projection with parallel relationships merged, as NetworKit's
# Louvain gets the simple undirected graph (bench/baselines/README.md).
ALGORITHMS = {
    "pagerank": (
        {"orientation": "NATURAL"},
        (
            "CALL gds.pageRank.stats('g', {maxIterations: 20, tolerance: 0.0, dampingFactor: 0.85, concurrency: $c}) "
            "YIELD ranIterations, computeMillis RETURN ranIterations AS iterations, computeMillis"
        ),
    ),
    "wcc": (
        {"orientation": "NATURAL"},
        (
            "CALL gds.wcc.stats('g', {concurrency: $c}) YIELD componentCount, computeMillis "
            "RETURN componentCount AS components, computeMillis"
        ),
    ),
    "louvain": (
        {"orientation": "UNDIRECTED", "aggregation": "SINGLE"},
        (
            "CALL gds.louvain.stats('g', {concurrency: $c}) YIELD communityCount, modularity, ranLevels, computeMillis "
            "RETURN communityCount AS communities, modularity, ranLevels AS levels, computeMillis"
        ),
    ),
}


def java_home() -> str:
    """A Java 21 runtime, which Neo4j 2026.x supports (21 or 25)."""
    if home := os.environ.get("JAVA_HOME"):
        return home
    try:
        return subprocess.run(["/usr/libexec/java_home", "-v", "21"], check=True, capture_output=True, text=True, encoding="utf-8").stdout.strip()
    except (OSError, subprocess.CalledProcessError):
        sys.exit("gds_run.py: set JAVA_HOME to a Java 21 or 25 runtime")


def free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return s.getsockname()[1]


def configure(work: Path, port: int) -> dict[str, str]:
    """A neo4j.conf of our own under work/conf, and the environment that points Neo4j at it."""
    conf = work / "conf"
    conf.mkdir(parents=True)
    settings = {
        "server.directories.data": work / "data",
        "server.directories.logs": work / "logs",
        "server.directories.run": work / "run",
        "server.directories.plugins": HOME / "plugins",
        "server.memory.heap.initial_size": HEAP,
        "server.memory.heap.max_size": HEAP,
        "server.memory.pagecache.size": PAGECACHE,
        "server.bolt.listen_address": f"127.0.0.1:{port}",
        "server.http.enabled": "false",
        "server.https.enabled": "false",
        "dbms.security.auth_enabled": "false",
        "dbms.security.procedures.unrestricted": "gds.*",
        "dbms.usage_report.enabled": "false",
    }
    (conf / "neo4j.conf").write_text("".join(f"{k}={v}\n" for k, v in settings.items()), encoding="utf-8")
    return os.environ | {"NEO4J_CONF": str(conf), "NEO4J_HOME": str(HOME), "JAVA_HOME": java_home()}


def import_store(work: Path, env: dict[str, str], edges: Path, nodes: int) -> None:
    """neo4j-admin's bulk import of the edge list, with a node file of ids 0..nodes-1 and one-line
    headers (the edge list itself has none)."""
    csv = work / "csv"
    csv.mkdir()
    (csv / "nodes-header.tsv").write_text("id:ID\n", encoding="ascii")
    with open(csv / "nodes.tsv", "w", encoding="ascii") as f:
        f.writelines(f"{i}\n" for i in range(nodes))
    (csv / "edges-header.tsv").write_text(":START_ID\t:END_ID\n", encoding="ascii")
    subprocess.run(
        [str(HOME / "bin" / "neo4j-admin"), "database", "import", "full", "neo4j",
         f"--nodes=N={csv / 'nodes-header.tsv'},{csv / 'nodes.tsv'}",
         f"--relationships=R={csv / 'edges-header.tsv'},{edges}",
         "--delimiter=TAB", "--id-type=integer", "--overwrite-destination"],
        env=env, check=True, stdout=sys.stderr,
    )


def start_server(env: dict[str, str], uri: str, timeout_s: float = 300) -> tuple[subprocess.Popen, neo4j.Driver]:
    server = subprocess.Popen([str(HOME / "bin" / "neo4j"), "console"], env=env, stdout=sys.stderr, stderr=sys.stderr,
                              start_new_session=True)
    driver = neo4j.GraphDatabase.driver(uri)
    deadline = time.monotonic() + timeout_s
    while True:
        try:
            driver.execute_query("RETURN 1")
            return server, driver
        except (neo4j.exceptions.ServiceUnavailable, neo4j.exceptions.DatabaseUnavailable, neo4j.exceptions.SessionExpired):
            if server.poll() is not None or time.monotonic() > deadline:
                driver.close()
                stop_server(server)
                sys.exit(f"gds_run.py: Neo4j did not start (exit {server.returncode}); see its log above")
            time.sleep(0.1)


def stop_server(server: subprocess.Popen) -> None:
    if server.poll() is None:
        os.killpg(server.pid, signal.SIGTERM)
        try:
            server.wait(120)
        except subprocess.TimeoutExpired:
            os.killpg(server.pid, signal.SIGKILL)
            server.wait()


def run(a: argparse.Namespace) -> None:
    work = Path(a.work).resolve()
    port = free_port()
    env = configure(work, port)
    projection, call = ALGORITHMS[a.algo]

    t = time.perf_counter()
    import_store(work, env, Path(a.edges).resolve(), a.nodes)
    import_s = time.perf_counter() - t

    t = time.perf_counter()
    server, driver = start_server(env, f"bolt://127.0.0.1:{port}")
    start_s = time.perf_counter() - t
    try:
        t = time.perf_counter()
        records, _, _ = driver.execute_query(
            "CALL gds.graph.project('g', 'N', {R: $p}) YIELD nodeCount, relationshipCount RETURN nodeCount, relationshipCount",
            p=projection,
        )
        project_s = time.perf_counter() - t
        graph = records[0].data()

        t = time.perf_counter()
        records, _, _ = driver.execute_query(call, c=CONCURRENCY)
        kernel_s = time.perf_counter() - t
        out = records[0].data()
    finally:
        driver.close()
        stop_server(server)

    result = {
        "nodes": graph["nodeCount"], "edges": graph["relationshipCount"], "concurrency": CONCURRENCY,
        "import_s": import_s, "start_s": start_s, "project_s": project_s,
        "e2e_s": import_s + start_s + project_s + kernel_s, "compute_ms": out.pop("computeMillis"),
    } | out
    # load_s is everything before the algorithm, as the other baselines report it.
    common.emit("gds", a.algo, import_s + start_s + project_s, kernel_s, result)


def version() -> None:
    java = subprocess.run(
        [java_home() + "/bin/java", "-version"], check=False, capture_output=True, text=True, encoding="utf-8"
    ).stderr.splitlines()
    print(f"neo4j {NEO4J} community, gds {GDS}, {java[0] if java else 'java ?'}, concurrency {CONCURRENCY}")


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--version", action="store_true", help="print the pinned versions and the Java runtime, and exit")
    p.add_argument("--algo", choices=sorted(ALGORITHMS))
    p.add_argument("--edges", help="tab-separated src dst edge list without comments (.el)")
    p.add_argument("--nodes", type=int, help="node count: ids are 0 .. nodes-1")
    p.add_argument("--work", help="an empty directory for the database, its configuration, and logs")
    a = p.parse_args()
    if a.version:
        version()
    elif a.algo and a.edges and a.nodes and a.work:
        run(a)
    else:
        p.error("--algo, --edges, --nodes, and --work are required")


if __name__ == "__main__":
    main()
