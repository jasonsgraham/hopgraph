# Benchmark datasets

Scripted, checksummed acquisition of every benchmark dataset (M0-07, [#7](https://github.com/jasonsgraham/hopgraph/issues/7)). [`datasets.toml`](datasets.toml) lists the sources and conversion steps; [`datasets.lock`](datasets.lock) pins the SHA-256 of every downloaded file and every step output.

| Dataset | Tier | Nodes | Edges | Directed | Source format | On disk |
| :--- | :--- | ---: | ---: | :--- | :--- | ---: |
| soc-LiveJournal1 | small | 4.8M | 69.0M | yes | SNAP edge list (gzip) → plain and comment-free text | 2.4 GB |
| com-Orkut | small | 3.1M | 117.2M | no | SNAP edge list (gzip) → plain and comment-free text | 4 GB |
| ogbn-arxiv | small | 169K | 1.2M | yes | OGB raw CSV (zip) | 0.2 GB |
| LDBC SNB SF1 | small | 3.2M | 17.3M | yes | LDBC CsvBasic → Kùzu 0.11.3 export | 4 GB |
| ogbn-products | full | 2.4M | 61.9M | no | OGB raw CSV (zip) | 3 GB |
| twitter-2010 | full | 41.7M | 1.47B | yes | SNAP edge list (gzip) → plain text | 32 GB |
| com-Friendster | full | 65.6M | 1.81B | no | SNAP edge list (gzip) → plain text | 42 GB |
| ogbn-papers100M | full | 111.1M | 1.62B | yes | OGB NumPy `.npz` (zip) → text edge list, raw float32 features | 207 GB |

LDBC counts are the Kùzu export's node and relationship rows (8 node and 23 relationship tables).

## Usage

```console
$ python3 -m venv bench/.venv
$ bench/.venv/bin/pip install --require-hashes -r bench/datasets/requirements.txt   # kuzu==0.11.3, for LDBC only
$ bench/.venv/bin/python bench/datasets/fetch --tier small       # development machines
$ bench/.venv/bin/python bench/datasets/fetch --tier full        # benchmark machines (bench/machines.md)
$ bench/datasets/fetch --list                                    # tiers, disk use, pin status
$ bench/datasets/fetch twitter-2010 com-Orkut                    # specific datasets
```

Data goes to `$HOPGRAPH_DATA` (default `bench/data/`, which is not committed). Everything already present is re-hashed and verified, so rerunning `fetch` checks a cache; deleting a file or directory makes `fetch` reproduce it.

- **Downloads** use 8 parallel HTTP range requests (`--jobs`), because SNAP serves about 1 MB/s per connection. Interrupted downloads resume from `*.part`.
- **Conversions** produce text where the source isn't text: `npz-edges` writes papers100M's `edge_index` as a `src,dst` edge list (about 7 minutes and 29 GB). OGB zips are extracted with their CRC-32s checked. SNAP files are text edge lists, which the edge-list ingest reads as gzip directly; `gunzip` also keeps plain copies of soc-LiveJournal1 and com-Orkut for scan and parsing benchmarks, whose targets are set on uncompressed text.
- **LDBC SNB SF1** is loaded into Kùzu 0.11.3 with [`kuzu-ldbc-sf1.cypher`](kuzu-ldbc-sf1.cypher) (Kùzu's own LDBC schema) and exported twice with `EXPORT DATABASE`: as Parquet (`kuzu-export-parquet/`) and as CSV with headers (`kuzu-export-csv/`). Loading and export run on one thread, which makes the export byte-for-byte reproducible.

## Pinning

A path missing from `datasets.lock` is an error unless `--pin` is given, which records it. A checksum mismatch is always an error; to accept a changed upstream file deliberately, delete its lock entry and rerun with `--pin`, and say why in the commit.

The small tier is pinned. The full-tier files are pinned by size in `datasets.toml` and get their SHA-256 pins on their first fetch, on `ref-mac` with `HOPGRAPH_DATA` on its external drive (bench/machines.md), committed from there. The Kùzu export pins come from macOS arm64; if Linux produces different bytes, the first Linux fetch reports the mismatch.

## Tests

```console
$ python3 -m unittest discover -s bench/datasets -v
```

They cover parallel range downloads, resume after interruption, servers without range support, short responses, lock pinning and mismatch, directory tree hashes, and every `.npy` edge layout (2×E and E×2, C and Fortran order, stored and compressed).
