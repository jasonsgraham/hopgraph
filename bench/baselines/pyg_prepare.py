#!/usr/bin/env python3
"""Builds the ogbn-products arrays the PyG baseline loads (M0-34), from OGB's raw CSVs.

    pyg_prepare.py [--data-dir DIR]

Reads `ogbn-products/ogb` (pinned in bench/datasets/datasets.lock) with DuckDB and writes
`ogbn-products/pyg/`: the undirected graph as CSR in both directions (`rowptr.npy`, `col.npy`, int64,
as PyG's own ogbn-products loader symmetrizes it), node features (`x.npy`, float32 2,449,029 x 100),
labels (`y.npy`), the sales-ranking train split (`train.npy`), and `manifest.json`, which the
harness uses as the build's identity. Runs under bench/.venv; takes a few minutes, mostly gzip.
"""

from __future__ import annotations

__lazy_modules__ = ["argparse", "json", "numpy"]

import argparse
import json
import os
from pathlib import Path

import duckdb  # eager: every step reads through it
import numpy as np

DEFAULT_DATA = Path(os.environ.get("HOPGRAPH_DATA", Path(__file__).resolve().parents[1] / "data"))


def csv(con: duckdb.DuckDBPyConnection, path: Path, columns: int, kind: str = "BIGINT") -> list[np.ndarray]:
    """The file's columns as numpy arrays (no header; OGB's raw files have none)."""
    quoted = path.as_posix().replace("'", "''")
    spec = ", ".join(f"'c{i}': '{kind}'" for i in range(columns))
    result = con.execute(f"SELECT * FROM read_csv('{quoted}', header = false, columns = {{{spec}}})").fetchnumpy()
    return [result[f"c{i}"] for i in range(columns)]


def main() -> None:
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--data-dir", type=Path, default=DEFAULT_DATA)
    a = p.parse_args()
    raw = a.data_dir / "ogbn-products" / "ogb" / "raw"
    split = a.data_dir / "ogbn-products" / "ogb" / "split" / "sales_ranking"
    out = a.data_dir / "ogbn-products" / "pyg"
    out.mkdir(parents=True, exist_ok=True)
    con = duckdb.connect()

    (nodes,) = (int(v) for v in csv(con, raw / "num-node-list.csv.gz", 1)[0])
    src, dst = csv(con, raw / "edge.csv.gz", 2)
    # Both directions, sorted by source: CSR of the symmetric graph (no self-loops or duplicates to merge).
    rows = np.concatenate([src, dst])
    cols = np.concatenate([dst, src])
    order = np.lexsort((cols, rows))
    rows, cols = rows[order], cols[order]
    rowptr = np.zeros(nodes + 1, dtype=np.int64)
    np.cumsum(np.bincount(rows, minlength=nodes), out=rowptr[1:])
    np.save(out / "rowptr.npy", rowptr)
    np.save(out / "col.npy", cols)

    x = np.stack(csv(con, raw / "node-feat.csv.gz", 100, "FLOAT"), axis=1)
    np.save(out / "x.npy", x)
    (y,) = csv(con, raw / "node-label.csv.gz", 1)
    np.save(out / "y.npy", y)
    (train,) = csv(con, split / "train.csv.gz", 1)
    np.save(out / "train.npy", train)

    manifest = {
        "dataset": "ogbn-products", "built_from": "ogbn-products/ogb", "builder": "bench/baselines/pyg_prepare.py",
        "duckdb": duckdb.__version__, "numpy": np.__version__,
        "nodes": nodes, "directed_edges": int(cols.size), "features": list(x.shape), "train_nodes": int(train.size),
    }
    (out / "manifest.json").write_text(json.dumps(manifest, indent=1) + "\n", encoding="utf-8")
    print(json.dumps(manifest))


if __name__ == "__main__":
    main()
