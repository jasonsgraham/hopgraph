# Ingest spec

- **Status**: draft
- **Owner**: ING
- **Issue**: #9 (M0-11)
- **Architecture sections**: §2 (ingest), §1.0 (`specs/` in the bundle), §1.2 (IDs and namespaces), §1.4 (properties, attach, features), §1.5 (catalog), §4.5 (`reorder`, `topology_encoding`), §6.2–§6.3 and §6.7 (surfaces, `rebuild`)
- **Machine-readable schema**: [ingest-spec.schema.json](ingest-spec.schema.json) (JSON Schema 2020-12)

## Scope

An ingest spec is the complete, editable description of how input files become a graph: which file plays which role, how to read it, which columns are keys, labels, types, and properties, and the options that shape the result. The sniffer proposes one (`hopgraph sniff`, `db.sniff()`, the explorer's ingest screen), the user may edit it, and ingest executes it. Every ingest stores the spec it applied in the new generation's `specs/` directory, and `hopgraph rebuild` re-runs those specs.

This spec defines every field, its default, and the sniffer evidence behind it; the JSON serialization; versioning; how Python, the CLI, and Cypher map onto the spec; the Kùzu export translation; and the validation errors. It doesn't define how ingest executes (architecture §2.5), the bundle layout of `specs/` (bundle-format spec, M0-12), or the corpus expected-outcome format (M0-16), which embeds ingest specs.

## Specification

### Document

A spec is a JSON object (see [Serialization](#serialization)):

| Field | Type | Required | Default | Meaning |
| :--- | :--- | :--- | :--- | :--- |
| `spec_version` | integer | yes | — | Format version, currently `1` ([Versioning](#versioning)) |
| `description` | string | no | none | Free text; never interpreted |
| `inputs` | array of [input](#inputs) | yes | — | Input files and frames, in order. Order matters: it fixes physical ID ranges (architecture §1.2) and the "first" row for deduplication |
| `namespaces` | map of name → [namespace](#namespaces) | no | Every namespace the inputs use, with defaults | Logical-ID namespaces |
| `relationship_types` | map of name → [relationship type](#relationship-types) | no | Every type the inputs produce, with defaults | Per-type directedness and duplicate policy |
| `options` | [options](#options) | no | All defaults | Spec-level options |

Any combination of roles is valid as long as some input defines edges (`edges`, `adjacency`, or `mixed`) or `options.allow_node_only` is `true`.

Names (inputs, labels, relationship types, namespaces, properties) are non-empty UTF-8 strings of at most 255 bytes without NUL. Names that aren't Cypher identifiers are written in backticks in queries.

### Authored and resolved specs

- An **authored** spec is what a user writes or edits. Any field with a default may be omitted.
- A **resolved** spec has every field filled in, from the sniffer or from defaults, and records the files it read (`resolved_files`). Sniffing returns a resolved spec; ingest resolves whatever it receives before running and stores the resolved form in `specs/`.
- Resolution never changes a field the author set. If an authored value conflicts with the data (a named column doesn't exist, a declared type doesn't parse), ingest fails with the errors under [Validation](#validation) rather than overriding it.
- Storing resolved specs keeps `rebuild` reproducible when sniffer heuristics or defaults change in later releases.

### Inputs

Each input is one file, a set of same-schema files, or one in-memory frame, with one role.

#### Common fields

| Field | Type | Default | Sniffed from | Meaning |
| :--- | :--- | :--- | :--- | :--- |
| `name` | name | The file stem (all extensions removed) of the first path, or the frame name; made unique by appending `_2`, `_3`, … | File name | Identifies the input in references (`row_of`), errors, the ingest report, and rejects file names |
| `description` | string | none | — | Free text |
| `role` | enum | required in a resolved spec; sniffed when omitted | Header names, column count and types, row counts (see [Sniffer](#sniffer)) | `edges`, `adjacency`, `nodes`, `node_features`, `edge_features`, or `mixed` (architecture §2.1) |
| `path` | string or array of strings | exactly one of `path` and `frame` | — | Files, globs, directories, or URLs ([Paths](#paths)) |
| `frame` | name | exactly one of `path` and `frame` | — | An in-memory Arrow, Polars, pandas, or NumPy object registered under this name by the caller ([Frames](#frames)) |
| `format` | enum | `auto` | Magic bytes, then extension | `csv` (any delimited text), `jsonl`, `parquet`, `arrow` (IPC file or Feather v2), `npy`, `npz`. `auto` is authored-only |
| `compression` | enum | `auto` | Magic bytes (gzip `1f 8b`, zstd `28 b5 2f fd`) | `none`, `gzip`, `zstd`. `auto` is authored-only. Applies to `csv` and `jsonl` |
| `mode` | enum | Per format, architecture §2.7: `import` for `csv`, `jsonl`, compressed `.npz` members, frames persisted into a bundle, and every URL; `attach` for `parquet`, `arrow`, `npy`, and stored `.npz` members | — | `attach` keeps the file in place as virtual columns; `import` copies data into the bundle. Topology and the ID index are always built in the bundle |
| `csv` | [dialect](#delimited-text-dialect) | Sniffed | See the dialect table | Required in a resolved spec when `format` is `csv`; not allowed otherwise |
| `array` | [array options](#arrays) | Sniffed | `.npy` header, `.npz` member names | Required in a resolved spec when `format` is `npy` or `npz`; not allowed otherwise |
| `property` | name | The `.npz` member name, or the file stem for `.npy` | — | Array inputs with role `node_features` or `edge_features`: the property the array becomes |
| `properties` | [properties](#properties) | All non-key columns, sniffed types | Column types | Tabular inputs: which columns become properties, and how |
| `resolved_files` | array | Written by resolution | — | Output only: one entry per file read, `{path, size, mtime, fingerprint}`, with absolute paths (URLs as given) and the fingerprint defined by the bundle-format spec. Ingest overwrites it; authors don't write it |

#### Role `edges`

One edge per row, or an `edge_index` array.

| Field | Type | Default | Sniffed from | Meaning |
| :--- | :--- | :--- | :--- | :--- |
| `source`, `target` | column ref | First and second columns | Header names `src`, `source`, `from`, `u`, `head` / `dst`, `target`, `to`, `v`, `tail` (case-insensitive, also with `_id` or `Id` suffixes); otherwise columns 0 and 1 | Endpoint columns. Not allowed for arrays, whose layout fixes them |
| `source_namespace`, `target_namespace` | name | `default` | — | Namespace of each endpoint's logical ID |
| `type` | name, or `{"column": ref}` | The input name, uppercased, with each run of characters other than ASCII letters and digits replaced by `_`, and `_` prepended if it starts with a digit (`soc-LiveJournal1` → `SOC_LIVEJOURNAL1`) | A low-cardinality string column named `type`, `rel_type`, `label`, or `relationship` | Fixed relationship type, or a column holding one type per row (one file can populate many types) |
| `edge_id` | column ref | none | A unique column named `edge_id`, `eid`, or `id` | Logical edge identifiers used only to match `edge_features` keyed `by: edge_id`; the column is also kept as a property unless excluded |
| `on_missing_endpoint` | enum | `create` | — | When the endpoint's namespace has node inputs and an endpoint isn't among their IDs: `create` the node (counted and reported), `skip` the edge (counted), or `fail`. Endpoints in a namespace with no node inputs are always created and not counted as missing |
| `properties` | properties | Every column other than `source`, `target`, `edge_id`, and a `type` column | — | Edge properties. A headerless third numeric column is named `weight` (`rename: {"column2": "weight"}`) |

#### Role `adjacency`

One node per line, followed by its neighbors (`1 2 5 9` means edges 1→2, 1→5, 1→9). The first field is the source; every later field is a target. Rows may have any number of fields, including one (a node with no listed neighbors, which is still created).

| Field | Type | Default | Meaning |
| :--- | :--- | :--- | :--- |
| `source_namespace`, `target_namespace` | name | `default` | Namespaces of the first field and of the neighbors |
| `type` | name | Derived from the input name, as for `edges` | Relationship type (a column form isn't available) |

Adjacency inputs have no properties, and only `csv` format is allowed. A symmetric adjacency list of an undirected graph lists each edge from both ends; with `duplicates: keep` it would store every edge twice, so the ingest report warns when an undirected type is fully reciprocal and `duplicates` is `keep`.

#### Role `nodes`

| Field | Type | Default | Sniffed from | Meaning |
| :--- | :--- | :--- | :--- | :--- |
| `id` | column ref | First column | A unique column named `id`, `node_id`, `nid`, `key`, or `name`, case-insensitive | Logical node ID |
| `id_namespace` | name | `default` | — | Namespace of the IDs |
| `label` | name, list of names, or `{"column": ref, "separator": string or null}` | The namespace's `implicit_label` | A low-cardinality string column named `label`, `labels`, `type`, `kind`, or `category`; `separator` from a consistent `;` or `|` inside its values | Fixed labels, or a column holding labels, optionally list-valued with `separator`. A null or empty label value gives the row no label from this column |
| `properties` | properties | Every column other than `id` and a `label` column | — | Node properties |

IDs must be unique within the namespace across all node inputs; a repeat fails ingest (`duplicate_node_id`) unless `options.on_error` is `skip`, which rejects the later row.

#### Role `node_features`

Values per existing node: a feature matrix, labels, or any per-node columns. Feature inputs don't create nodes.

| Field | Type | Default | Sniffed from | Meaning |
| :--- | :--- | :--- | :--- | :--- |
| `key` | node key | Sniffed; required in a resolved spec | A key column matching a node ID column by name or values; otherwise a row count equal to a node input's rows (`row_of`) or to a dense namespace's ID count (`logical_id`) | How rows align with nodes (below) |
| `on_missing_key` | enum | `fail` | — | A key that matches no node: `fail`, or `skip` the row (counted) |
| `properties` / `property` | | All non-key columns / the array | — | What the values become |

Node keys:

| Form | Meaning |
| :--- | :--- |
| `{"by": "id", "column": ref, "namespace": name}` | Row matches the node whose logical ID is the column's value. `namespace` defaults to `default` |
| `{"by": "row_of", "input": name}` | Row $r$ belongs to the node of row $r$ of the named `nodes` input. Row counts must be equal |
| `{"by": "logical_id", "namespace": name, "first": n}` | Row $r$ belongs to the node with integer logical ID $first + r$ (`first` defaults to 0). This is OGB's layout. The namespace's `id_type` must be an integer type, and every node from $first$ to $first + rows - 1$ must exist |

#### Role `edge_features`

Values per existing edge.

| Field | Type | Default | Meaning |
| :--- | :--- | :--- | :--- |
| `key` | edge key | Sniffed; required in a resolved spec | How rows align with edges (below) |
| `on_missing_key` | enum | `fail` | A key that matches no edge: `fail`, or `skip` the row (counted) |
| `properties` / `property` | | All non-key columns / the array | What the values become |

Edge keys:

| Form | Meaning |
| :--- | :--- |
| `{"by": "edge_id", "column": ref}` | Matches the `edge_id` value of an edge from any `edges` input of this spec. Edge IDs must be unique across those inputs (`edge_id_not_unique`) |
| `{"by": "endpoints", "source": ref, "target": ref, "type": name, "source_namespace": name, "target_namespace": name}` | Matches the edge of `type` between the two endpoints (for an undirected type, in either orientation). `type` may be omitted when the spec produces exactly one type. The pair must identify one edge: parallel edges fail with `endpoints_not_unique` unless the type uses `duplicates: dedupe` |
| `{"by": "row_of", "input": name}` | Row $r$ belongs to the edge from row $r$ of the named `edges` input. Rows are counted as read, including rows rejected under `on_error: skip`, and feature rows of rejected or skipped edges are dropped. Row counts must be equal |

#### Role `mixed`

Node and edge records in one file (architecture §2.1), e.g. `v 1 Person` / `e 1 2 KNOWS`. Rows of the two kinds may have different field counts.

| Field | Type | Default | Sniffed from | Meaning |
| :--- | :--- | :--- | :--- | :--- |
| `discriminator` | `{"column": ref, "node_value": string, "edge_value": string}` | Sniffed; required in a resolved spec | A low-cardinality first column whose two values split rows into two consistent schemas. Common pairs: `v`/`e`, `n`/`e`, `node`/`edge` | Which rows are nodes and which are edges. Rows with any other value are parse errors |
| `node_records` | `nodes` mapping: `id`, `id_namespace`, `label`, `properties` | Sniffed | The node rows' columns | Node rows, with column refs into the full row |
| `edge_records` | `edges` mapping: `source`, `target`, namespaces, `type`, `edge_id`, `properties`, `on_missing_endpoint` | Sniffed | The edge rows' columns | Edge rows, with column refs into the full row |

`mixed` inputs must be `csv` or `jsonl`. A node row here creates a node just like a `nodes` input row.

#### Column references

A column ref is:

- a **name**: the header name for `csv`; the field name for `parquet`, `arrow`, and frames; a dotted path for `jsonl` (`"actor.id"` reads `{"actor": {"id": …}}`);
- a **position**: a 0-based integer;
- a **path array** (`jsonl` only), for keys containing dots: `["meta.v2", "id"]`.

Headerless `csv` columns are named `column0`, `column1`, … for references and as default property names. Names are case-sensitive; a miss fails with `column_not_found`, which suggests the nearest name.

### Delimited-text dialect

The `csv` object, required in a resolved spec when `format` is `csv`:

| Field | Type | Default | Sniffed from |
| :--- | :--- | :--- | :--- |
| `delimiter` | one character, or `"whitespace"` | Sniffed | Candidates `,` `\t` `|` `;` `:` space and whitespace runs, scored by how consistent field counts are across sample lines. A single character wins over `whitespace` when they tie; `whitespace` wins when runs of mixed spaces and tabs appear |
| `quote` | one character or `null` | `"` | Whether fields start and end with `"` or `'`. `null` disables quoting |
| `escape` | one character or `null` | `null` | `null` means RFC 4180: a quote inside a quoted field is doubled. `\` when the sample shows backslash-escaped quotes |
| `header` | boolean | Sniffed | Present if the first row's types differ from the body's (e.g. strings over integers). Low confidence when every column is a string |
| `comment` | array of prefixes | `[]` | Leading lines starting with `#` or `%` (SNAP and Matrix Market style), or `//` |
| `null_tokens` | array of strings | `[""]` | Unquoted fields equal to a token are null; a quoted `""` is an empty string. The sniffer adds `NA`, `N/A`, `null`, `NULL`, `NaN`, `\N`, or `-` when that token is the only non-parsing value in a non-string column |
| `skip_rows` | integer | `0` | Leading lines before the header or first row that don't match the dialect (titles, banners), not counting comment lines |
| `ragged_rows` | enum | `error` | Rows with fewer fields than the header: `error` (a parse error, subject to `on_error`), or `pad` with nulls. Extra fields are always an error. Doesn't apply to `adjacency` or `mixed` inputs |

Common rules: UTF-8 only, with or without a BOM (any other encoding is a parse error naming the first invalid byte); line endings `\n` or `\r\n`, detected per file; blank lines are skipped; with `whitespace`, leading and trailing whitespace on a line is ignored.

### Arrays

The `array` object, required in a resolved spec when `format` is `npy` or `npz`:

| Field | Type | Default | Meaning |
| :--- | :--- | :--- | :--- |
| `member` | string | Sniffed: for `edges`, the member named `edge_index`; for features, `node_feat`, `x`, or `edge_attr` | `.npz` only: the member to read |
| `layout` | enum | `auto` | `edges` only: `2xE` (row 0 sources, row 1 targets, the PyG convention), `Ex2` (one edge per row), or `auto` from the shape. A 2×2 array is read as `2xE` |

Array rules:

- `edges` arrays must hold integers; values are logical IDs in the endpoint namespaces.
- For `node_features` and `edge_features`, a 1-D array becomes a scalar property and an N×d array becomes a `FixedSizeList<T, d>` feature column. The element type comes from the array: signed and unsigned integers, `float32`, or `float64` (other dtypes fail with `unsupported_dtype`).
- A stored `.npz` member can be attached; a compressed member is imported by streaming decompression (architecture §1.4D). Setting `mode: attach` on a compressed member fails with `attach_not_possible`.

### Properties

The `properties` object of a tabular input (and of `mixed` records):

| Field | Type | Default | Meaning |
| :--- | :--- | :--- | :--- |
| `include` | `"all"` or array of column refs | `"all"` | Columns that become properties. `"all"` means every column the role doesn't use as a key, type, label, or discriminator |
| `exclude` | array of column refs | `[]` | Columns dropped (applied after `include`) |
| `rename` | map of column name → property name | `{}` | Property names that differ from column names. Headerless columns and Kùzu exports' prefixed columns (`a.firstName`) use it |
| `types` | map of property name → type | Sniffed for every property in a resolved spec | Each property's type ([Types](#types)) |
| `features` | map of feature-column name → `{columns, type}` | Sniffed | Columns packed into one `FixedSizeList` feature column (architecture §1.4D). `columns` is an array of refs, `{"prefix": "f"}` (every column whose name starts with the prefix followed by digits, in numeric order), or `{"from": ref, "to": ref}` (an inclusive range in file order). `type` is the element type: `float32` (default) or `float64`, or an integer type. Packed columns don't also become separate properties |

The sniffer proposes a feature column for a run of at least 8 adjacent numeric columns named `<prefix><digits>` (`f0 … f127`), or for at least 8 adjacent unnamed float columns. It names the column after the prefix, or `features`.

When several inputs define the same property on the same kind of element, the types must agree after widening: integer widths widen to the widest, integers and floats widen to `float64`, and `dictionary` and `string` merge as `string`. Any other mismatch fails with `property_type_conflict`, naming both inputs.

### Types

| Type | Meaning | Sniffed when |
| :--- | :--- | :--- |
| `bool` | Boolean. Text: `true`/`false`, `t`/`f`, case-insensitive | Every non-null value is a boolean token |
| `integer` | Signed integer; ingest picks the narrowest of `int8` … `int64` that holds every value, and widens to `float64` or falls back to `string` if later rows need it | Every non-null value is an integer (`0`/`1` columns stay `integer`) |
| `int8` … `int64`, `uint8` … `uint64` | Fixed widths. Explicit only: a value that doesn't fit is a parse error | Never |
| `float32`, `float64` | IEEE floats; text parses decimal, exponent, `inf`, `nan` | `float64` when every non-null value is numeric and some aren't integers |
| `string` | UTF-8 string (Arrow string-view) | Anything else |
| `dictionary` | Dictionary-encoded string | A string column whose distinct count in the sample is at most 5% of its rows and at most 65,536 |
| `date` | Calendar date | Every value matches one date format |
| `timestamp` | Date and time without a time zone, microsecond precision | Every value matches a timestamp format without an offset |
| `timestamp_tz` | An instant (UTC) | Every value carries `Z` or a numeric offset |
| `duration` | Elapsed time, microsecond precision. Text: ISO 8601 durations (`PT1H30M`) | Never |
| `decimal(p,s)` | Fixed-point decimal | Never (explicit only) |
| `list<T>` | List of `T`. Text: the values separated by `;` inside the field | Never (explicit only) |
| `struct<name: T, …>` | Struct. Native in `jsonl`, `parquet`, `arrow`; not available for `csv` | Native struct fields in typed sources |

- In `parquet`, `arrow`, frames, and arrays, types come from the source schema and are never sniffed. Sources' own types map to these one to one, and an unsupported type fails with `unsupported_type`.
- A type may be written as an object to give parsing details: `{"type": "date", "format": "%d/%m/%Y"}` (strftime patterns), or `{"type": "timestamp_tz", "timezone": "America/Chicago"}`, which reads values without an offset in that zone.
- Sniffed date and timestamp formats are ISO 8601 (`YYYY-MM-DD`, with `T` or a space before the time, optional fractional seconds, optional `Z` or `±HH[:MM]`) and the slash forms `MM/DD/YYYY` and `DD/MM/YYYY`. A slash format is high confidence only when some value has a day above 12; otherwise it is low confidence.
- A column of integers that look like epoch times stays `integer`; reading it as a timestamp is an explicit override.
- Logical IDs are typed by their namespace's `id_type`, not by `properties.types`.

### Namespaces

| Field | Type | Default | Sniffed from | Meaning |
| :--- | :--- | :--- | :--- | :--- |
| `id_type` | enum | Sniffed | The ID values of every input in the namespace: `int64` if all are integers, `uint64` if some exceed the `int64` range, else `string`. Integers with leading zeros (`007`) make it `string` | Type of the logical IDs. All inputs feeding a namespace share it |
| `id_property` | name | The `id` column name of the namespace's first `nodes` input, else `id` | — | The property under which queries see the logical ID (architecture §1.2) |
| `implicit_label` | name or `null` | `Node` for `default`; the namespace's own name for any other | — | Label given to nodes created from edge endpoints, and the default label of node inputs in the namespace. `null` creates them unlabeled |
| `dense_ids` | enum | `auto` | — | `auto` uses the dense-integer fast path (architecture §1.2) when its conditions hold; `off` always builds the dictionary (for tests and for namespaces expected to grow sparsely) |

A namespace named after a label (`Paper` for `:Paper` nodes) lets `(p:Paper {id: 42})` plan as an ID lookup (architecture §1.2).

Physical IDs follow input order: each `nodes` input (and each `mixed` input's node rows) gets the next range, with its files in sorted path order and rows in file order. Nodes created from endpoints follow all node rows, one range per namespace, ordered by logical ID (integers numerically, strings by UTF-8 bytes), so the numbering is the same at any thread count. `options.reorder` replaces this order when allowed (architecture §1.2).

### Relationship types

| Field | Type | Default | Meaning |
| :--- | :--- | :--- | :--- |
| `directed` | boolean | `true` | Undirected types are stored as one symmetric partition (architecture §2.4). Directedness can't be sniffed; ingest reports reciprocity and suggests `directed: false` above 95% |
| `duplicates` | enum | `keep` | `keep` stores parallel edges (a multigraph). `dedupe` keeps the first edge per (source, target) pair in input order (inputs in order, files in sorted path order, rows in file order) and drops the rest with their properties; for undirected types, $u\to v$ and $v\to u$ are one pair. Self-loops are stored once either way |

### Options

| Field | Type | Default | Meaning |
| :--- | :--- | :--- | :--- |
| `reorder` | enum | `none` ([decision 0010](../decisions/0010-reorder.md)) | Node renumbering for locality: `none`, `degree`, or `bfs` (architecture §1.2, §4.5). Applies only to namespaces this ingest creates and that no attached node file pins |
| `topology_encoding` | enum | `fixed` ([decision 0009](../decisions/0009-topology-encoding.md)) | `fixed` or `compressed` (blocked delta and bit-packing, with the per-partition fixed-width fallback; for topologies that approach `memory_limit`). Byte layouts in [bundle-format.md](bundle-format.md#binary-files). Applies to the partitions this ingest writes |
| `id_width` | enum | `auto` | Node and edge physical-ID width: `auto` picks u32 when the counts fit; `u64` forces 64-bit; `u32` fails with `id_width_exceeded` if the counts don't fit. Fixed by the first ingest into a bundle; later ingests must match or be `auto` |
| `on_error` | enum | `fail` | `fail` stops at the first parse or validation error in the data. `skip` writes each bad row to the rejects file and continues (architecture §2.6) |
| `rejects_directory` | path or `null` | `null`: `<bundle>/rejects/gen-<N>/`, or for a temporary database `<temp database>/rejects/` (deleted on close) | Where `skip` writes `<input name>.csv`, with columns `file`, `line`, `column`, `reason`, `text` |
| `allow_node_only` | boolean | `false` | Permits a spec with no edge-defining input |

### Paths

- A `path` string is a local path, a glob, a directory, or a URL (`http(s)://`, `s3://`, `gs://`, `az://`, `hf://`). An array concatenates its entries, each expanded in turn.
- Globs support `*`, `?`, `[…]`, and `**` (any depth). A directory means the regular files directly inside it, excluding names starting with `.` or `_` (Hadoop and Spark write `.crc` and `_SUCCESS` files beside data). Expansion is sorted by UTF-8 bytes of the full path. A pattern that matches nothing fails with `input_not_found`.
- URL globs are expanded by listing for object stores (`s3`, `gs`, `az`, `hf`); `http(s)` URLs can't be globbed.
- All files of one input must share format, compression, dialect, and schema; a file that differs fails with `schema_mismatch`, naming the file and the first differing column.
- Relative paths are resolved against the directory of the spec file when the spec is loaded from a file (CLI `--spec`, `IngestSpec.load`), and against the current directory otherwise. `path` keeps what the author wrote; `resolved_files` records absolute paths.
- Credentials are never part of a spec: remote access uses each provider's standard environment and configuration chain (architecture §2.2). Specs are stored in bundles and shared, so secrets must not enter them.

### Frames

`frame` names an object the caller passes alongside the spec, e.g. `db.ingest(spec, frames={"orders": df})` or, in Cypher, a parameter. Types come from its Arrow schema. A frame is read through the Arrow C Data Interface without a copy and imported only when it is persisted in a bundle. A resolved frame input records no `resolved_files`. `rebuild` can't re-read frames, so it reports the input as dropped (architecture §6.7).

### Sniffer

The sniffer proposes a resolved spec from a sample of each input, never a full pass (architecture §2.3).

**Sample** (sizes provisional until M1 tunes them on the corpus): the first 1 MiB plus 15 evenly spaced 64 KiB chunks of a seekable file larger than 4 MiB (or the whole file if smaller); the first 4 MiB after decompression of a compressed stream; footers and schemas of `parquet`, `arrow`, `npy`, and `npz` inputs; the first, middle, and last file of a multi-file input. Chunks start at the first line break inside them.

**Order**: container and compression → dialect → header → column types → role → mapping and keys → namespaces and ID types → feature packing → relationship types and labels. Each step uses the earlier results, and authored fields are taken as given.

**Role rules**, first match wins:

1. An array whose shape is 2×E or E×2 with an integer dtype, or an `.npz` with an `edge_index` member → `edges`.
2. Header names matching both endpoint lists (see `source`, `target`) → `edges`.
3. A first column whose low-cardinality values split rows into two consistent schemas → `mixed`.
4. A node-ID column name (see `id`) and other columns → `nodes`, unless every ID matches IDs of another input, which makes it `node_features` keyed `by: id`.
5. No header and exactly two integer columns, or three with a numeric third → `edges` (third column `weight`).
6. Integer tokens with a varying count per line → `adjacency`.
7. No key column and a row count equal to an `edges` input's rows → `edge_features` (`row_of`); equal to a `nodes` input's rows → `node_features` (`row_of`); equal to a dense integer namespace's size → `node_features` (`logical_id`). Ties between candidates are low confidence.
8. Otherwise the role is unresolved and the sniff reports it.

**Result**: `db.sniff()`, `hopgraph sniff --json`, and `CALL hopgraph.sniff()` return the resolved spec and a list of findings:

```json
{
  "pointer": "/inputs/0/csv/header",
  "confidence": "low",
  "message": "every column is a string, so the first row may be a header or data",
  "alternatives": [true, false],
  "override": "inputs[0].csv.header = true"
}
```

`pointer` is an RFC 6901 JSON Pointer into the spec; `confidence` is `high` or `low`; `override` is a statement in the Python form. Findings cover every low-confidence guess, plus high-confidence notes worth showing (a mixed column fell back to `string`, a null token was added). Under `sniff_strict` (settings spec), any low-confidence finding makes sniff-and-ingest calls (`read_graph`, `db.ingest` without a complete spec, `hopgraph <files>`) fail with `ingest_ambiguous`, which quotes the finding.

Fields that are never sniffed and always take their defaults unless authored: `directed`, `duplicates`, `on_missing_endpoint`, `on_missing_key`, `mode`, every namespace except `default` (inputs are put in `default` unless authored otherwise), and every option.

### Validation

A spec is checked in three stages. Every error names the input (by `name` and position) and the field by JSON Pointer.

1. **Structure**, against [ingest-spec.schema.json](ingest-spec.schema.json): types, enums, required fields, and unknown fields. An unknown field fails with `spec_unknown_field` and the nearest known name; unknown fields aren't ignored, because a misspelled option would otherwise change nothing silently.
2. **Consistency**, before any data is read:
   - role-specific fields only on their roles (`source` on `edges` and `edge_records`, `key` on feature roles, …), and the fields each role requires in a resolved spec;
   - `row_of` references name an existing input of the right role;
   - every namespace and relationship type that is used is defined or defaultable, and no relationship type is produced as both a `type` column value and an undirected fixed type with conflicting settings;
   - `mode: attach` only where allowed (`attach_not_possible`);
   - at least one edge-defining input unless `allow_node_only` (`no_edges`);
   - against the existing bundle for an append ingest: matching `id_type` per namespace (`namespace_conflict`), matching `directed` per type (`relationship_type_conflict`), and a compatible `id_width`.
3. **Data**, while ingesting: parse errors (file, line, column, offending text, expected type), duplicate node IDs, missing endpoints and keys under `fail`, feature alignment, uniqueness of `edge_id` and of endpoint pairs, and type conflicts. These follow `on_error`.

| Code | Stage | Meaning |
| :--- | :--- | :--- |
| `spec_invalid` | 1 | Structure violation; the message gives the pointer and the expectation |
| `spec_unknown_field` | 1 | Field not in this spec version |
| `spec_version_unsupported` | 1 | `spec_version` newer than this release supports; names the minimum HopGraph version |
| `input_not_found` | 2 | A path, glob, or URL matches nothing |
| `column_not_found` | 2 | A column ref doesn't exist; suggests the nearest name |
| `attach_not_possible` | 2 | `attach` on text, a compressed `.npz` member, a URL, or a persisted frame |
| `no_edges` | 2 | No edge-defining input and `allow_node_only` is `false` |
| `namespace_conflict` | 2, 3 | Inputs or the existing bundle disagree on a namespace's `id_type` |
| `relationship_type_conflict` | 2 | An append ingest changes a type's `directed` or `duplicates` |
| `id_width_exceeded` | 3 | `id_width: u32` but the counts need u64 |
| `schema_mismatch` | 2 | Files of one input differ in format or schema |
| `unsupported_type`, `unsupported_dtype` | 2 | A source type or array dtype HopGraph can't store |
| `ingest_ambiguous` | 2 | A low-confidence guess under `sniff_strict` |
| `parse_error` | 3 | A row doesn't match the dialect or a value doesn't parse as its type |
| `duplicate_node_id` | 3 | A logical ID repeats within a namespace's node inputs |
| `missing_endpoint` | 3 | Under `on_missing_endpoint: fail` |
| `missing_key` | 3 | A feature row matches no node or edge under `on_missing_key: fail` |
| `feature_alignment` | 3 | A positional (`row_of`, `logical_id`) input's row count doesn't match |
| `edge_id_not_unique`, `endpoints_not_unique` | 3 | A feature key matches more than one edge |
| `property_type_conflict` | 3 | Incompatible types for one property across inputs |

The ingest report (architecture §2.6) lists, per input, rows read, rows rejected, types inferred and widened, implicit nodes created, missing endpoints, duplicates dropped, self-loops, attach-to-import downgrades with their reason (an attached node file whose IDs aren't consecutive on the dense path, architecture §1.2), and per type the reciprocity.

### Serialization

- **Format**: JSON (RFC 8259), UTF-8 without BOM. A spec file conventionally ends in `.hopspec.json`. Python dicts and Cypher maps carry the same structure in-process.
- **Canonical form**, which HopGraph writes for resolved specs (in `specs/`, `hopgraph sniff --json`, `IngestSpec.to_json()`): 2-space indentation, LF line endings, a trailing newline; object keys in the order of this spec's tables, with map keys (names) sorted by UTF-8 bytes; every field present. Equal specs serialize to equal bytes.
- JSON has no comments; use the `description` fields.
- Numbers are integers only. Floats never appear in a spec.

### Versioning

- `spec_version` is an integer, currently `1`.
- Adding an optional field whose default keeps the earlier meaning doesn't change the version. Renaming or removing a field, changing a field's meaning, or changing a non-provisional default increments it.
- Provisional defaults (sniffer sample sizes) may change once without a version bump, when M1 tunes them; `reorder` and `topology_encoding` were decided this way in M0-41 (`none`, `fixed`). Resolved specs written earlier keep their explicit values, so stored specs still rebuild the same.
- A release reads every `spec_version` from 1 up to its own and upgrades older specs in memory; it writes only its own version. A newer version fails with `spec_version_unsupported`. Because unknown fields are errors, a spec that uses an optional field added in a later release fails on an earlier one with `spec_unknown_field`, naming the field.
- This policy holds from 0.1, before the bundle format is stable: spec files are user assets that outlive bundles.

### Surfaces

Every surface builds the same spec.

**Python** (architecture §6.3):

- `db.sniff(*paths, **authored)` returns a `SniffResult` with `.spec` (an `IngestSpec`) and `.findings`. `IngestSpec` mirrors the JSON field names as attributes, renders readably in Jupyter, and has `to_json()`, `IngestSpec.from_json(text)`, `IngestSpec.load(path)`, and `save(path)`.
- `db.ingest(spec)` accepts an `IngestSpec`, a dict, or a path to a spec file, plus `frames={name: frame}`.
- `db.ingest(edges=…, nodes=…, adjacency=…, node_features=…, edge_features=…, mixed=…, directed=…, **options)` is shorthand: each role keyword takes a path, a list of paths, or a frame, and becomes inputs with that role (frames are registered under the keyword name, with a numeric suffix for lists); `directed=False` sets `directed: false` on every relationship type produced; remaining keywords are `options` fields. The result is sniffed for everything else.
- `hopgraph.read_graph(*paths, **shorthand)` sniffs the paths, including their roles, into a temporary database, accepting the same keywords.

**CLI** (architecture §6.2):

- `hopgraph sniff <paths…>` prints a readable rendering (non-normative) and the findings; `--json` prints the canonical sniff result.
- `hopgraph ingest <bundle> --edges <paths…> --nodes … --adjacency … --node-features … --edge-features … --mixed … [--undirected] [--reorder …] [--topology-encoding …] [--on-error skip]` builds the shorthand spec. `--spec <file>` takes a complete spec and can't be combined with the role flags.
- `hopgraph <paths…>` and `hopgraph ui <paths…>` sniff into a temporary database.

**Cypher** (architecture §3.1): `CALL hopgraph.sniff(['a.csv', 'b.csv'])` yields one row with columns `spec` (a map) and `findings` (a list of maps); `CALL hopgraph.ingest(<map>)` ingests a spec map. Frames are passed as parameters and named in `frame`.

**`LOAD FROM … WITH (options)`** (architecture §2.8) takes the reader fields of an input: `format`, `compression`, `csv`, `array`, and `properties.types`. Omitted fields are sniffed with the same rules.

### Kùzu export translation

A directory containing Kùzu's `schema.cypher` and `copy.cypher` (from `EXPORT DATABASE` in Kùzu 0.11, or a compatible LadybugDB release) is recognized by the sniffer and translated into an ordinary resolved spec, which can be reviewed and edited like any other.

| Kùzu | Spec |
| :--- | :--- |
| `CREATE NODE TABLE T (…, PRIMARY KEY(k))` | Namespace `T` (`id_type` from the key's type, `id_property` = `k`, `implicit_label` = `T`) |
| `COPY T (cols…) FROM "f"` for a node table | Input `T`, role `nodes`, `id_namespace: T`, `label: T`, `id` = the key column |
| `CREATE REL TABLE R (FROM A TO B, props…)` | Relationship type `R`, `directed: true`, `duplicates: keep` |
| `COPY R (props…) FROM "f" (from='A', to='B')` | Input `R_A_B` (or `R` when the table has one FROM/TO pair), role `edges`, `source` = column 0, `target` = column 1, `source_namespace: A`, `target_namespace: B`, `type: R`, `on_missing_endpoint: fail` |
| Column headers `a.<col>` (nodes), `a.<key>`, `b.<key>`, `r.<prop>` (relationships), in CSV and Parquet | `properties.rename` maps each to the schema's column name |
| Column types `INT64`, `INT32`, `INT16`, `INT8`, `UINT64` … `UINT8`, `DOUBLE`, `FLOAT`, `BOOL`, `STRING`, `DATE`, `TIMESTAMP`, `INTERVAL`, `DECIMAL(p,s)`, `T[]`, `STRUCT(…)`, `UUID` | `int64`, `int32`, `int16`, `int8`, `uint64` … `uint8`, `float64`, `float32`, `bool`, `string`, `date`, `timestamp`, `duration`, `decimal(p,s)`, `list<T>`, `struct<…>`, `string`. `SERIAL` maps to `int64`. `BLOB`, `MAP`, `UNION`, and `JSON` fail with `unsupported_type` |
| CSV options in `COPY` (`header`, `delim`, `quote`, `escape`) | The `csv` dialect; Parquet files keep `mode: attach` |
| Relationship multiplicity (`MANY_ONE`, `ONE_MANY`, …) | Not enforced before 1.0; listed in the ingest report. From 1.0, a uniqueness constraint (architecture §1.5) |
| `macro.cypher`, `index.cypher` | Ignored, with a finding |

Node inputs come first in the translated spec, in `copy.cypher` order, so each node table gets one contiguous physical-ID range.

## Examples

One example per input class. Each block is a complete spec that validates against [ingest-spec.schema.json](ingest-spec.schema.json). Example 1 is fully resolved; the rest are authored specs, showing only what the author or the sniffer's key decisions supply.

| # | Input class | Roles | Formats |
| :--- | :--- | :--- | :--- |
| 1 | Headerless directed edge list (SNAP) | `edges` | `csv` (tab), gzip |
| 2 | Undirected edge list with reciprocal duplicates | `edges` | `csv` (whitespace), gzip |
| 3 | Edge list with header, string IDs, typed properties | `edges` | `csv` |
| 4 | Adjacency list | `adjacency` | `csv` (whitespace) |
| 5 | Nodes with labels and properties, plus edges | `nodes`, `edges` | `csv` |
| 6 | Bipartite graph with colliding IDs | `nodes`, `edges`, namespaces | `csv` |
| 7 | OGB-style node features and labels | `edges`, `node_features` | `csv`, gzip |
| 8 | Edge features, positional and keyed | `edges`, `edge_features` | `csv` |
| 9 | Mixed node and edge records | `mixed` | `csv` (whitespace) |
| 10 | Nested JSON records | `edges` | `jsonl` |
| 11 | Attached columnar files | `nodes`, `edges` | `parquet` |
| 12 | NumPy arrays | `edges`, `node_features` | `npz` |
| 13 | In-memory frames | `nodes`, `edges` | frames |
| 14 | Remote multi-file input | `edges` | `parquet` from S3 |
| 15 | Directory of CSV parts | `edges` | `csv` |
| 16 | Kùzu export | `nodes`, `edges`, namespaces | `csv` |

### 1. Headerless directed edge list

`soc-LiveJournal1.txt.gz` from SNAP: four `#` comment lines, then tab-separated integer pairs. `hopgraph sniff soc-LiveJournal1.txt.gz --json` returns this spec with no findings, so `hopgraph.read_graph("soc-LiveJournal1.txt.gz")` needs no review step.

```json
{
  "spec_version": 1,
  "inputs": [
    {
      "name": "soc-LiveJournal1",
      "role": "edges",
      "path": "soc-LiveJournal1.txt.gz",
      "format": "csv",
      "compression": "gzip",
      "mode": "import",
      "csv": {
        "delimiter": "\t",
        "quote": null,
        "escape": null,
        "header": false,
        "comment": ["#"],
        "null_tokens": [""],
        "skip_rows": 0,
        "ragged_rows": "error"
      },
      "source": 0,
      "target": 1,
      "source_namespace": "default",
      "target_namespace": "default",
      "type": "SOC_LIVEJOURNAL1",
      "on_missing_endpoint": "create",
      "properties": {
        "include": "all",
        "exclude": [],
        "rename": {},
        "types": {},
        "features": {}
      },
      "resolved_files": [
        {
          "path": "/data/hopgraph/soc-LiveJournal1/soc-LiveJournal1.txt.gz",
          "size": 259619239,
          "mtime": "2026-12-12T01:40:11Z",
          "fingerprint": "(defined by the bundle-format spec)"
        }
      ]
    }
  ],
  "namespaces": {
    "default": { "id_type": "int64", "id_property": "id", "implicit_label": "Node", "dense_ids": "auto" }
  },
  "relationship_types": {
    "SOC_LIVEJOURNAL1": { "directed": true, "duplicates": "keep" }
  },
  "options": {
    "reorder": "none",
    "topology_encoding": "fixed",
    "id_width": "auto",
    "on_error": "fail",
    "rejects_directory": null,
    "allow_node_only": false
  }
}
```

### 2. Undirected edge list with reciprocal duplicates

`com-orkut.ungraph.txt.gz` lists each friendship once, but some inputs of this kind list both orientations; `dedupe` collapses them. Python: `hopgraph.read_graph("com-orkut.ungraph.txt.gz", directed=False)` plus the type name.

```json
{
  "spec_version": 1,
  "inputs": [
    { "path": "com-orkut.ungraph.txt.gz", "role": "edges", "type": "FRIEND", "csv": { "delimiter": "whitespace" } }
  ],
  "relationship_types": {
    "FRIEND": { "directed": false, "duplicates": "dedupe" }
  }
}
```

### 3. Edge list with header, string IDs, typed properties

`transfers.csv`:

```text
from_account,to_account,amount,ts
ACC-0012,ACC-9921,250.00,2026-03-01 09:30:00
ACC-9921,ACC-0012,19.99,2026-03-02 17:05:12
```

The sniffer finds the header, the endpoints (`from_…`, `to_…`), and `float64` and `timestamp` types; the author asks for exact decimals and Chicago local time.

```json
{
  "spec_version": 1,
  "inputs": [
    {
      "path": "transfers.csv",
      "role": "edges",
      "source": "from_account",
      "target": "to_account",
      "type": "TRANSFER",
      "properties": {
        "types": {
          "amount": "decimal(12,2)",
          "ts": { "type": "timestamp_tz", "timezone": "America/Chicago" }
        }
      }
    }
  ],
  "namespaces": { "default": { "id_type": "string", "id_property": "account" } }
}
```

### 4. Adjacency list

`graph.adj`, an undirected graph with each edge listed from both ends:

```text
1 2 5 9
2 1
5 1 9
9 1 5
```

```json
{
  "spec_version": 1,
  "inputs": [ { "path": "graph.adj", "role": "adjacency", "type": "LINK" } ],
  "relationship_types": { "LINK": { "directed": false, "duplicates": "dedupe" } }
}
```

This stores 4 nodes and 4 edges: {1,2}, {1,5}, {1,9}, and {5,9}.

### 5. Nodes with labels and properties, plus edges

`users.csv` (`id,name,age,roles` with roles like `admin;staff`) and `follows.csv` (`src,dst,since`):

```json
{
  "spec_version": 1,
  "inputs": [
    {
      "path": "users.csv",
      "role": "nodes",
      "id": "id",
      "label": { "column": "roles", "separator": ";" },
      "properties": { "types": { "age": "int16" } }
    },
    {
      "path": "follows.csv",
      "role": "edges",
      "source": "src",
      "target": "dst",
      "type": "FOLLOWS",
      "on_missing_endpoint": "fail",
      "properties": { "types": { "since": "date" } }
    }
  ]
}
```

Users with an empty `roles` value get no label from the column; without the `label` field they would all get `Node`.

### 6. Bipartite graph with colliding IDs

`papers.csv` (`id,title,year`), `authors.csv` (`id,name`), and `writes.csv` (`author_id,paper_id,position`). Paper 7 and author 7 are different nodes.

```json
{
  "spec_version": 1,
  "inputs": [
    { "path": "papers.csv", "role": "nodes", "id": "id", "id_namespace": "Paper" },
    { "path": "authors.csv", "role": "nodes", "id": "id", "id_namespace": "Author" },
    {
      "path": "writes.csv",
      "role": "edges",
      "source": "author_id",
      "target": "paper_id",
      "source_namespace": "Author",
      "target_namespace": "Paper",
      "type": "WROTE",
      "on_missing_endpoint": "fail"
    }
  ],
  "namespaces": {
    "Paper": { "id_type": "int64" },
    "Author": { "id_type": "int64" }
  }
}
```

Each node gets its namespace's `implicit_label` (`Paper`, `Author`), so `MATCH (p:Paper {id: 7})` is an ID lookup in the `Paper` namespace.

### 7. OGB-style node features and labels

ogbn-arxiv's raw files: `edge.csv.gz` (headerless integer pairs), `node-feat.csv.gz` (169,343 rows of 128 floats, row $i$ = node $i$), `node-label.csv.gz` and `node_year.csv.gz` (one value per row, same alignment).

```json
{
  "spec_version": 1,
  "inputs": [
    { "path": "arxiv/raw/edge.csv.gz", "role": "edges", "type": "CITES" },
    {
      "path": "arxiv/raw/node-feat.csv.gz",
      "role": "node_features",
      "key": { "by": "logical_id", "namespace": "default", "first": 0 },
      "properties": { "features": { "x": { "columns": { "from": 0, "to": 127 }, "type": "float32" } } }
    },
    {
      "path": "arxiv/raw/node-label.csv.gz",
      "role": "node_features",
      "key": { "by": "logical_id" },
      "properties": { "rename": { "column0": "label" }, "types": { "label": "int16" } }
    },
    {
      "path": "arxiv/raw/node_year.csv.gz",
      "role": "node_features",
      "key": { "by": "logical_id" },
      "properties": { "rename": { "column0": "year" } }
    }
  ],
  "namespaces": { "default": { "id_type": "int64", "id_property": "paper" } }
}
```

The sniffer proposes all three `logical_id` keys from row counts that equal the dense namespace's size, and the `x` feature column from 128 adjacent unnamed float columns; it flags the keys as low confidence only if another input has the same row count.

### 8. Edge features, positional and keyed

`roads.csv` (`from,to`), `road-attrs.csv` (`lanes,length_m`, one row per row of `roads.csv`), and `ratings.csv` (`from,to,stars`, keyed by endpoints):

```json
{
  "spec_version": 1,
  "inputs": [
    { "name": "roads", "path": "roads.csv", "role": "edges", "source": "from", "target": "to", "type": "ROAD" },
    {
      "path": "road-attrs.csv",
      "role": "edge_features",
      "key": { "by": "row_of", "input": "roads" }
    },
    {
      "path": "ratings.csv",
      "role": "edge_features",
      "key": { "by": "endpoints", "source": "from", "target": "to", "type": "ROAD" },
      "on_missing_key": "skip"
    }
  ],
  "relationship_types": { "ROAD": { "directed": false, "duplicates": "dedupe" } }
}
```

### 9. Mixed node and edge records

`graph.txt`:

```text
v 1 Person Ada
v 2 Person Grace
e 1 2 KNOWS 1952
```

```json
{
  "spec_version": 1,
  "inputs": [
    {
      "path": "graph.txt",
      "role": "mixed",
      "csv": { "delimiter": "whitespace", "header": false },
      "discriminator": { "column": 0, "node_value": "v", "edge_value": "e" },
      "node_records": {
        "id": 1,
        "label": { "column": 2 },
        "properties": { "include": [3], "rename": { "column3": "name" } }
      },
      "edge_records": {
        "source": 1,
        "target": 2,
        "type": { "column": 3 },
        "properties": { "include": [4], "rename": { "column4": "since" } }
      }
    }
  ]
}
```

### 10. Nested JSON records

`events.jsonl`, one GitHub-style event per line: `{"actor": {"login": "ada"}, "repo": {"name": "hopgraph"}, "type": "WatchEvent", "created_at": "2026-03-01T09:30:00Z"}`.

```json
{
  "spec_version": 1,
  "inputs": [
    {
      "path": "events.jsonl",
      "role": "edges",
      "format": "jsonl",
      "source": "actor.login",
      "target": "repo.name",
      "source_namespace": "User",
      "target_namespace": "Repo",
      "type": { "column": "type" },
      "properties": { "include": ["created_at"] }
    }
  ],
  "namespaces": { "User": { "id_type": "string" }, "Repo": { "id_type": "string" } }
}
```

Each event type (`WatchEvent`, `ForkEvent`, …) becomes its own relationship type, all directed by default. Only the referenced fields are decoded.

### 11. Attached columnar files

`people.parquet` (`person_id`, `name`, `embedding` as a fixed-size list) and `knows.parquet` (`p1`, `p2`, `since`) stay in place; only topology and the ID index are built.

```json
{
  "spec_version": 1,
  "inputs": [
    { "path": "lake/people.parquet", "role": "nodes", "id": "person_id", "label": "Person" },
    { "path": "lake/knows.parquet", "role": "edges", "source": "p1", "target": "p2", "type": "KNOWS" }
  ]
}
```

Both default to `mode: attach`. If `person_id` values aren't consecutive integers, the dense path can't keep the attached rows aligned, so ingest imports the node properties instead and reports the downgrade.

### 12. NumPy arrays

ogbn-papers100M: `data.npz` with compressed members `edge_index` (2 × 1.6B), `node_feat` (111M × 128), and `node_year`; `node-label.npz` with `node_label`.

```json
{
  "spec_version": 1,
  "inputs": [
    {
      "path": "papers100M-bin/raw/data.npz",
      "role": "edges",
      "array": { "member": "edge_index", "layout": "2xE" },
      "type": "CITES"
    },
    {
      "name": "features",
      "path": "papers100M-bin/raw/data.npz",
      "role": "node_features",
      "array": { "member": "node_feat" },
      "property": "x",
      "key": { "by": "logical_id" }
    },
    {
      "name": "labels",
      "path": "papers100M-bin/raw/node-label.npz",
      "role": "node_features",
      "array": { "member": "node_label" },
      "property": "label",
      "key": { "by": "logical_id" }
    }
  ]
}
```

The members are compressed, so all three are imported once by streaming decompression; later opens map the native feature column without a copy.

### 13. In-memory frames

```python
import polars as pl, hopgraph

users = pl.read_parquet("users.parquet")
edges = pl.read_csv("edges.csv")
db = hopgraph.connect()
db.ingest(nodes=users, edges=edges, directed=False)
```

The shorthand builds, and then resolves, this spec:

```json
{
  "spec_version": 1,
  "inputs": [
    { "frame": "nodes", "role": "nodes" },
    { "frame": "edges", "role": "edges" }
  ],
  "relationship_types": { "EDGES": { "directed": false } }
}
```

In a temporary database the frames are read in place; `db.save("graph.hop")` imports them.

### 14. Remote multi-file input

```json
{
  "spec_version": 1,
  "inputs": [
    {
      "path": "s3://graph-lake/transactions/2026/*.parquet",
      "role": "edges",
      "source": "payer",
      "target": "payee",
      "type": "PAID"
    }
  ]
}
```

The glob is expanded by listing, in sorted key order. Remote inputs are always imported; credentials come from the AWS environment and configuration chain.

### 15. Directory of CSV parts

A Spark job wrote `out/part-00000.csv` … `out/part-00199.csv` with headers, plus `out/_SUCCESS` and `out/.part-00000.csv.crc`:

```json
{
  "spec_version": 1,
  "inputs": [ { "path": "out/", "role": "edges", "source": "src", "target": "dst", "type": "LINK" } ]
}
```

The 200 part files are read in sorted path order; `_SUCCESS` and the `.crc` files are excluded.

### 16. Kùzu export

`hopgraph sniff ldbc-export/` translates Kùzu's `schema.cypher` and `copy.cypher`. Abridged to two node tables and two relationship tables from the LDBC SNB SF1 export (CSV form):

```json
{
  "spec_version": 1,
  "inputs": [
    {
      "name": "Person",
      "path": "ldbc-export/Person.csv",
      "role": "nodes",
      "csv": { "delimiter": ",", "header": true },
      "id": "a.id",
      "id_namespace": "Person",
      "label": "Person",
      "properties": {
        "rename": {
          "a.firstName": "firstName", "a.lastName": "lastName", "a.gender": "gender",
          "a.birthday": "birthday", "a.creationDate": "creationDate",
          "a.locationIP": "locationIP", "a.browserUsed": "browserUsed"
        },
        "types": {
          "firstName": "string", "lastName": "string", "gender": "string", "birthday": "int64",
          "creationDate": "int64", "locationIP": "string", "browserUsed": "string"
        }
      }
    },
    {
      "name": "Organisation",
      "path": "ldbc-export/Organisation.csv",
      "role": "nodes",
      "csv": { "delimiter": ",", "header": true },
      "id": "a.id",
      "id_namespace": "Organisation",
      "label": "Organisation",
      "properties": {
        "rename": { "a.label": "label", "a.name": "name", "a.url": "url" },
        "types": { "label": "string", "name": "string", "url": "string" }
      }
    },
    {
      "name": "knows",
      "path": "ldbc-export/knows_Person_Person.csv",
      "role": "edges",
      "csv": { "delimiter": ",", "header": true },
      "source": 0,
      "target": 1,
      "source_namespace": "Person",
      "target_namespace": "Person",
      "type": "knows",
      "on_missing_endpoint": "fail",
      "properties": { "rename": { "r.creationDate": "creationDate" }, "types": { "creationDate": "int64" } }
    },
    {
      "name": "studyAt",
      "path": "ldbc-export/studyAt_Person_Organisation.csv",
      "role": "edges",
      "csv": { "delimiter": ",", "header": true },
      "source": 0,
      "target": 1,
      "source_namespace": "Person",
      "target_namespace": "Organisation",
      "type": "studyAt",
      "on_missing_endpoint": "fail",
      "properties": { "rename": { "r.classYear": "classYear" }, "types": { "classYear": "int32" } }
    }
  ],
  "namespaces": {
    "Person": { "id_type": "int64", "id_property": "id", "implicit_label": "Person" },
    "Organisation": { "id_type": "int64", "id_property": "id", "implicit_label": "Organisation" }
  },
  "relationship_types": {
    "knows": { "directed": true, "duplicates": "keep" },
    "studyAt": { "directed": true, "duplicates": "keep" }
  }
}
```

The full translation of the SF1 export has 8 node and 23 relationship inputs (3,181,724 nodes and 17,256,038 edges, bench/datasets). For the Parquet export, the same spec names `.parquet` files, drops `csv`, and attaches them.

## Open questions

1. **Half-precision features** (ING, STOR): should `float16` feature columns be supported natively (Arrow `HalfFloat`), or converted to `float32` on import? Architecture §1.4D lists float32, float64, and integers only. Decide in M2.
2. **Sniffer sample sizes and thresholds** (ING): the sample, the 5% dictionary threshold, the 8-column feature-packing threshold, and the 95% reciprocity hint are provisional until M1 runs the sniffer on the corpus (M0-16).
3. **Fingerprint strength** (STOR): `resolved_files[].fingerprint` uses the sampled XXH3-128 fingerprint defined in [bundle-format.md](bundle-format.md#attached-files), which misses rare in-place edits that keep size, `mtime`, and the first and last MiB. `rebuild` relies on it to detect changed inputs; decide in M1 whether `rebuild --full` hashes whole inputs.
4. **Weighted adjacency lists** (ING): `1 2:0.5 5:1.0` is a common variant; support it, or require `edges`? Not in architecture §2.1; decide before M1 locks the adjacency reader.
5. **Logical ID types** (ING): architecture §1.2 mentions UUIDs; this spec stores them as `string`. A 16-byte `uuid` ID type would halve dictionary size; decide in M1.

## Differences from architecture.md

Resolved in architecture.md by M0-43 ([#33](https://github.com/jasonsgraham/hopgraph/issues/33)); kept as the record of what changed:

| Architecture | This spec | Resolution |
| :--- | :--- | :--- |
| §2.1 lists `directed` and `duplicates` under per-file column mapping | Both are per relationship type, in `relationship_types`; the Python and CLI `directed`/`--undirected` shorthands set them for every produced type | Move them to a per-type list in §2.1 |
| §2.1 has no `rename`, `edge_id`, `on_missing_key`, or feature keys | `properties.rename`; `edge_id`; `on_missing_key`; `row_of` / `logical_id` / `id` and `edge_id` / `endpoints` / `row_of` keys | Add to §2.1 |
| §2.1 spec-level options are `reorder`, `topology_encoding`; §2.6 has `on_error` | `options` also has `id_width`, `rejects_directory`, `allow_node_only` | Add to §2.1 |
| §1.2 / §1.5 don't say how implicit nodes are labeled or numbered | Per-namespace `implicit_label`; implicit nodes ordered by logical ID | Add to §1.2 |
| §1.2 names no namespace options | `id_type`, `id_property`, `implicit_label`, `dense_ids` | Add to §1.2 |
| §2.6: `rejects/<file>.csv` | `rejects_directory`, default `<bundle>/rejects/gen-<N>/<input name>.csv` with fixed columns | Update §2.6; bundle format (M0-12) reserves `rejects/` outside generations |
| §2.3 "Header names like `src`/`source`/`from`/`u`" | Full name lists for endpoints, IDs, labels, types | None needed beyond a pointer to this spec |
| §6.3 `db.sniff()` returns "an editable object" | `SniffResult` with `.spec` and `.findings`; `IngestSpec` I/O methods | Add to §6.3 |
| §1.4F: mixed values fall back to string | `integer` (auto width) widens to `float64` before falling back to `string` | Update §1.4F |
