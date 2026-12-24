# Messy-input corpus

Small fixture files covering every role, layout, container, dialect, and error case in architecture §2 and the [ingest spec](../specs/ingest-spec.md). Each fixture is paired with an expected-outcome file: the expected graph, or the expected error and its location. The corpus was built in M0-16 ([#14](https://github.com/jasonsgraham/hopgraph/issues/14)).

From M1 on, ingest is tested against it (PLAN M1 acceptance): every fixture ingests to its expected graph or fails with its expected error. The runner is `crates/hopgraph-ingest/tests/corpus.rs`, over `hopgraph-testkit`'s `corpus` module, in `cargo test`; it lists fixtures ingest can't run yet as pending, and `remote/` and `kuzu/` as deferred to M2. M1's sniffer tuning and reader fuzzing are seeded from it. Remote fixtures are served by the test servers of M0-17 ([#15](https://github.com/jasonsgraham/hopgraph/issues/15)).

```console
$ corpus/check              # validate every fixture; CI runs this
$ corpus/check --list       # fixtures and what each covers
$ corpus/generate           # rewrite the binary fixtures (see Binary fixtures)
$ corpus/serve -- COMMAND   # run COMMAND against the HTTP and S3 test servers (see Remote fixtures)
```

## Layout

```text
corpus/
  expected.schema.json      # JSON Schema of expected.json
  coverage.json             # the cases the corpus must cover, each with its source
  check                     # validator (Python; needs jsonschema)
  generate                  # writes the binary fixtures
  serve                     # local HTTP and S3-compatible test servers for the remote fixtures
  fixtures/<area>/<name>/   # one fixture: expected.json plus its input files
```

The fixture ID is its path under `fixtures/`, such as `dialect/bom`. Areas group fixtures by what they exercise: `dialect`, `compression`, `files`, `roles`, `graph`, `types`, `jsonl`, `arrays`, `columnar`, `kuzu`, `remote`, `errors`, and `spec`.

## Expected-outcome file

`expected.json` describes one ingest call and its result. The full structure is in [expected.schema.json](expected.schema.json).

| Field | Meaning |
| :--- | :--- |
| `corpus_version` | `1` |
| `description` | What the fixture exercises, and why the expected result is what it is |
| `covers` | Tags from [coverage.json](coverage.json) |
| `spec` | The authored ingest spec passed to ingest. Paths are relative to the fixture directory, which is how a spec loaded from a file resolves them (ingest-spec.md, Paths). Fields the fixture leaves to the sniffer are omitted |
| `settings` | Call-scope settings for the ingest call, such as `{"sniff_strict": false}`. Default: none, so `sniff_strict` is `true` |
| `sniff` | Optional assertions about the resolved spec (below) |
| `outcome` | `graph` or `error` |
| `graph` | The expected graph, when `outcome` is `graph` |
| `report` | Optional ingest-report counters |
| `rejects` | Rows written to the rejects file under `on_error: skip`, when there are any |
| `error` | The expected error, when `outcome` is `error` |

### `sniff`

| Field | Meaning |
| :--- | :--- |
| `resolved` | Map from an RFC 6901 JSON Pointer into the resolved spec to its expected value. Every listed pointer must resolve to that value. Pointers not listed aren't checked |
| `findings` | Sniffer findings (ingest-spec.md, Sniffer), each `{pointer, confidence}`. The list must name every low-confidence finding. High-confidence findings it names must appear, and others may |

### `graph`

| Field | Meaning |
| :--- | :--- |
| `nodes`, `edges` | Total node and edge counts. An undirected edge counts once |
| `namespaces` | Every namespace with nodes, each with `id_type` and `nodes`: the complete list of its nodes' logical IDs. An entry is either an ID or `{id, labels, properties}`. `labels`, when given, is the node's complete label set. `properties` names only the properties the fixture checks |
| `labels` | Node count per label, for every label. Unlabeled nodes aren't counted |
| `relationship_types` | Every relationship type, each with `directed`, `source_namespace` and `target_namespace` (default `default`), and `edges`: the complete edge multiset, as `[source, target]` or `[source, target, {properties}]` by logical ID. An endpoint in another namespace than the type's is written `{"namespace": …, "id": …}`, as for a Kùzu REL table with several FROM/TO pairs. Undirected edges compare as unordered pairs. As for nodes, `properties` names only what the fixture checks |
| `property_types` | Optional: `{"nodes": {namespace: {property: type}}, "edges": {type: {property: type}}}`, for the properties the fixture checks |

Types are the ingest spec's type names, with the width ingest chooses for `integer` (`int8` to `int64`). A feature column is `fixed_size_list<T, d>`.

Values are written in JSON as follows:

| Type | JSON value |
| :--- | :--- |
| Integers, floats | Number |
| `bool` | `true` or `false` |
| `string`, `dictionary` | String |
| `date` | `"2026-03-01"` |
| `timestamp` | `"2026-03-01T09:30:00"`, with fractional seconds only when nonzero |
| `timestamp_tz` | The UTC instant: `"2026-03-01T15:30:00Z"` |
| `duration` | ISO 8601: `"PT1H30M"` |
| `decimal(p,s)` | String with exactly `s` decimals: `"250.00"` |
| `list<T>`, feature columns | Array |
| Null | `null` |

### `report` and `rejects`

`report` asserts counters of the ingest report (architecture §2.6, ingest-spec.md, Validation). Only the counters it names are checked:

| Counter | Meaning |
| :--- | :--- |
| `implicit_nodes` | Nodes created from edge endpoints |
| `missing_endpoints` | Endpoints not among a namespace's node inputs, whether created or skipped |
| `duplicates_dropped` | Edges dropped by `duplicates: dedupe` |
| `self_loops` | Self-loops stored |
| `rows_rejected` | Rows written to rejects |
| `reciprocity` | Per relationship type: the fraction of edges whose reverse edge is also present |

`rejects` lists `{input, file, line, reason}` per rejected row, in order. `reason` is an error code.

### `error`

| Field | Meaning |
| :--- | :--- |
| `code` | The error code from ingest-spec.md, Validation |
| `pointer` | Spec errors: JSON Pointer to the field at fault |
| `suggestion` | `spec_unknown_field` and `column_not_found`: the nearest known name the error suggests |
| `input` | The input's `name` |
| `file` | Data errors: the file, relative to the fixture directory (or the URL) |
| `line` | Data errors: 1-based line in the decompressed text, counting every line, including the header, comments, and blank lines. A record with quoted newlines is at the line where it starts |
| `column` | Data errors: 1-based field number in the record. For a missing or extra field, the first field past the header's count or past the record's end. JSON Lines: the field path |
| `text` | The offending text: the field's raw text, or for a record with the wrong field count, the whole record |
| `expected` | What was expected: a type name, `"N fields"`, or `"UTF-8"` |

Only the fields an expected error lists are checked, so the message wording stays free. An implementation must report at least these fields; the corpus fixes their values.

## Conventions

- **Tiny inputs.** Every text fixture is small enough to verify by reading it, and expectations are written by hand. The checker makes them consistent with each other (counts against lists, namespaces against types), and M1's ingest is the cross-check against the data.
- **One case per fixture**, unless cases naturally occur together (nodes plus edges, for example). An error fixture has exactly one error, the first one ingest meets.
- **Sniffed or authored.** Fixtures about the sniffer (dialects, headers, roles) give a minimal spec, usually only `path`, and assert what the sniffer resolves. Fixtures about everything else author the fields that matter, so a sniffer change doesn't move them.
- **Line endings are part of the data.** `.gitattributes` marks the fixtures `-text`, so Git never converts them.

## Binary fixtures

Compressed, NumPy, Parquet, Arrow, and Kùzu export fixtures are written by [`generate`](generate) from data defined in the script. `corpus/check` decodes each gzip, zstd (Python 3.14+), `.npy`, and `.npz` fixture and compares it with that data. Parquet, Arrow, and the Kùzu exports need `pyarrow` and `kuzu` (bench/datasets/requirements.txt) to regenerate, so CI checks their presence only.

## Remote fixtures

Paths may start with `{http}` or `{s3}`. The test servers of M0-17 ([`serve`](serve)) serve `corpus/fixtures/` at those base URLs: `{http}/files/glob/parts/edges-1.csv` is `fixtures/files/glob/parts/edges-1.csv`, and `{s3}` is a bucket whose keys are the same relative paths. A remote fixture expects the same graph as the local fixture it reads.

`corpus/serve` starts both servers on free local ports and exports where they are, with fixed test credentials:

| Variable | Value |
| :--- | :--- |
| `HOPGRAPH_TEST_HTTP` | `{http}`: anonymous HTTP. GET and HEAD, single byte ranges, `ETag`, `Last-Modified`; no directory listings |
| `HOPGRAPH_TEST_HTTP_PRIVATE` | The same tree, answering 401 unless the request has `Authorization: Bearer $HOPGRAPH_TEST_HTTP_TOKEN` (the Hugging Face form) or Basic auth with `$HOPGRAPH_TEST_HTTP_USER` and `$HOPGRAPH_TEST_HTTP_PASSWORD` |
| `HOPGRAPH_TEST_S3` | `{s3}`, which is `s3://corpus`: [versitygw](https://github.com/versity/versitygw) 1.12.0 (Apache-2.0) over the fixtures directory, path-style, Signature V4 only |
| `AWS_ENDPOINT_URL`, `AWS_ACCESS_KEY_ID`, `AWS_SECRET_ACCESS_KEY`, `AWS_REGION` | The S3 endpoint and credentials, in the variables AWS SDKs, the AWS CLI 2.13+, and the `object_store` crate read from the environment |
| `AWS_ALLOW_HTTP`, `AWS_EC2_METADATA_DISABLED` | `true`: lets `object_store` use plain HTTP, and keeps clients from probing EC2 instance metadata for credentials |

`corpus/serve -- COMMAND` runs a command with these variables and stops the servers when it exits. `corpus/serve` alone prints them as `export` lines and runs until Ctrl-C, and `--env-file` also writes them to a file. `corpus/serve --check`, which CI runs on Linux x86-64 and arm64 and on macOS arm64, reads every file the remote fixtures name through both servers: whole, by byte range, and by `HEAD`, with S3 listings paged two keys at a time. It also checks that requests are refused without credentials, with a wrong token or secret, and for paths outside the fixtures.

The servers are for reading. versitygw serves the fixtures directory itself, so an S3 write would change the repository. versitygw is downloaded from its GitHub release on first use, checked against the SHA-256 pinned in `serve`, and kept in `target/test-servers/`. Builds are pinned for Linux and macOS only, so remote tests don't run on Windows.

## Coverage

[coverage.json](coverage.json) lists every case PLAN M0 names for the corpus, and every role, container, dialect feature, graph policy, and error code of architecture §2 and the ingest spec. `corpus/check` fails if a case has no fixture or a fixture names an unknown case. Two error codes have no fixture, each for the reason given in coverage.json: `relationship_type_conflict` needs an append ingest into an existing bundle, and `id_width_exceeded` needs more than 2^32 nodes.
