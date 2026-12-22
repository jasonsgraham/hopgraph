# Web API

- **Status**: draft
- **Owner**: FE (ARCH reviews)
- **Issue**: #12 (M0-14)
- **Architecture sections**: §7.1–§7.2 (explorer architecture and features), §2.3 and §2.8 (sniffing and ingest), §3.1 and §3.3D (queries, cancellation, progress), §4.2 (algorithm modes and `estimate`), §1.0 (write rules, lock)
- **Machine-readable description**: [web-api.openapi.yaml](web-api.openapi.yaml) (OpenAPI 3.1)
- **Mock server**: [`web/mock/`](../web/mock/) (`npm run mock` in `web/`)

## Scope

The HTTP API between the explorer app and the in-process server (`hopgraph-server`, architecture §7.1): launch and authentication, the resource model, JSON payloads, Arrow IPC result framing, jobs with progress events and cancellation, element-budget enforcement, write opt-in, and the error shape. The app and server ship in one binary, but the API is documented so that tools other than the bundled app can use it.

Out of scope: the app's UI; the Cypher language and plan format details (M3); the ingest spec (ingest-spec.md) and settings (settings.md), which this API carries unchanged.

## Specification

### Launch and transport

- `hopgraph ui` and `db.ui()` start an HTTP/1.1 server in the process that holds the database, bound to `127.0.0.1` on a random free port (architecture §7.1). `hopgraph ui --host <addr> --port <n>` binds elsewhere and prints a warning; the server never binds a non-loopback address otherwise.
- At start the server generates a **session token**: 32 random bytes from the OS CSPRNG, base64url without padding (43 characters). It lives until the server stops.
- The **launch URL** carries the token in the URL fragment: `http://127.0.0.1:<port>/#token=<token>`. Browsers never send fragments to servers, so the token stays out of server logs, `Referer` headers, and proxies. `hopgraph ui` opens this URL; `db.ui()` returns it and renders it inline in Jupyter.
- Static assets (`/`, `/assets/*`) are served without authentication, since they contain no data. The app reads the token from the fragment, removes the fragment from the address bar with `history.replaceState`, keeps the token in memory and in `sessionStorage` (so a reload in the same tab still works), and sends it on every API call.

### Authentication and request checks

Every request under `/api/` must pass, in order:

1. **Host**: the `Host` header must be `127.0.0.1:<port>`, `localhost:<port>`, or `[::1]:<port>` (or the explicitly bound address). This defeats DNS rebinding. Failure: `403 host_not_allowed`.
2. **Origin**: if an `Origin` header is present, it must be the server's own origin. The server sends no CORS headers, so browsers block cross-origin reads anyway. Failure: `403 origin_not_allowed`.
3. **Token**: `Authorization: Bearer <token>`, compared in constant time. Missing or wrong: `401 unauthorized`.

There are no cookies, so there is no ambient credential for cross-site requests to abuse, and the app works inside a Jupyter `<iframe>`, where third-party cookies are commonly blocked. Progress streams are read with `fetch` and a `ReadableStream`, not `EventSource`, because `EventSource` can't send headers; downloads are fetched and saved through a blob URL for the same reason.

Responses carry `Cache-Control: no-store`. HTML responses carry `Content-Security-Policy: default-src 'self'; connect-src 'self'; img-src 'self' data: blob:; style-src 'self'; frame-ancestors 'self' http://localhost:* http://127.0.0.1:*`.

### Conventions

- **Base path**: `/api/v1`. All JSON is UTF-8, `Content-Type: application/json`.
- **Field names** are snake_case. Clients ignore unknown response fields; servers reject unknown request fields with `400 request_invalid`, naming the field.
- **IDs in JSON**: physical node and edge IDs (u64, architecture §1.2) are decimal **strings** (`"42"`), because JSON numbers lose precision above 2^53. Logical IDs are strings as rendered by Cypher. In Arrow results, physical IDs are `uint64`.
- **Request size**: JSON bodies up to 16 MiB; larger fails with `413 payload_too_large`.
- **Timestamps** are RFC 3339 UTC strings.
- **Long work runs as jobs** ([Jobs](#jobs)). Requests that answer from catalog data or a bounded amount of work (schema, lookup, expansion, samples, sniffing, estimates) are synchronous.

### Errors

Every non-2xx response has the shared error body:

```json
{ "error": { "code": "setting_invalid_value", "message": "invalid value 'eight' for setting 'threads': expected an integer from 1 to 4096.", "details": { "setting": "threads" } } }
```

`code` is stable; `message` follows *what is wrong; why; how to fix it*; `details` is an optional object. Engine errors keep the codes defined in settings.md, ingest-spec.md, and bundle-format.md.

| HTTP | Codes |
| :--- | :--- |
| 400 | `request_invalid` (malformed JSON, unknown or missing field, bad enum; `details.pointer` is a JSON Pointer into the request) |
| 401 | `unauthorized` |
| 403 | `host_not_allowed`, `origin_not_allowed`, `writes_not_allowed`, `bundle_read_only` |
| 404 | `not_found` (unknown path, algorithm, label, or property), `job_not_found`, `setting_unknown` |
| 405 | `method_not_allowed` |
| 409 | `job_not_finished`, `result_not_available` (the job has no result of the requested kind), `setting_not_changeable` |
| 413 | `payload_too_large` |
| 422 | Engine errors for a well-formed request: `setting_invalid_value`, `setting_out_of_range`, `setting_not_available`, `memory_limit_exceeded`, `ingest_ambiguous`, `input_not_found`, `column_not_found`, `parse_error`, `cypher_syntax_error` and the other query errors defined in M3, … |
| 500 | `internal_error` |

A failed job reports the same error object in its `error` field, with the HTTP status of the request that reads it unaffected.

### Resources

| Method | Path | Purpose | Kind |
| :--- | :--- | :--- | :--- |
| GET | `/api/v1/session` | Server, database, and permission info | sync |
| GET | `/api/v1/settings` | Settings listing | sync |
| PUT | `/api/v1/settings/{name}` | Set a session value | sync |
| DELETE | `/api/v1/settings/{name}` | Reset a session value | sync |
| GET | `/api/v1/schema` | Catalog and statistics | sync |
| POST | `/api/v1/queries` | Run Cypher (`run`, `explain`, `profile`) | job |
| POST | `/api/v1/searches` | Property search (column scan) | job |
| POST | `/api/v1/lookup` | Nodes by logical ID | elements |
| POST | `/api/v1/expand` | Neighbors of nodes, capped per node | elements |
| POST | `/api/v1/sample` | Random or top-k nodes | elements |
| POST | `/api/v1/coarsen` | Groups by a categorical property, or one group's members | elements |
| GET | `/api/v1/algorithms` | Algorithm catalog | sync |
| POST | `/api/v1/algorithms/{name}/estimate` | Memory estimate | sync |
| POST | `/api/v1/algorithms/{name}/runs` | Run in a mode | job |
| GET | `/api/v1/files` | Browse server-side directories for ingest inputs | sync |
| POST | `/api/v1/sniff` | Proposed ingest spec and findings | sync |
| POST | `/api/v1/ingest` | Run an ingest spec | job |
| POST | `/api/v1/materialize` | Import a virtual column (architecture §1.4C) | job |
| POST | `/api/v1/refresh` | Re-validate attached files (architecture §1.0) | job |
| POST | `/api/v1/exports` | Export a result or selection to a file | job |
| GET | `/api/v1/jobs` | Jobs of this server, newest first | sync |
| GET | `/api/v1/jobs/{id}` | One job | sync |
| DELETE | `/api/v1/jobs/{id}` | Cancel a job | sync |
| GET | `/api/v1/jobs/{id}/events` | Progress events (`text/event-stream`) | stream |
| GET | `/api/v1/jobs/{id}/result` | Rows (Arrow) or file download | stream |
| GET | `/api/v1/jobs/{id}/elements` | The graph elements of a result (Arrow) | elements |
| GET | `/api/v1/jobs/{id}/plan` | Plan of an `explain` or `profile` query | sync |
| GET | `/api/v1/selection` | The explorer's current selection | sync |
| PUT | `/api/v1/selection` | Replace the selection (read by `db.ui_selection()`) | sync |

### Session

`GET /api/v1/session` returns:

| Field | Type | Meaning |
| :--- | :--- | :--- |
| `api_version` | string | `"1"` |
| `hopgraph_version` | string | Server version |
| `database` | object | `path` (string or null for a temporary database), `temporary`, `read_only`, `empty` (no generation with data yet), `generation` (integer) |
| `allow_writes` | boolean | Whether the server was started with `--allow-writes` / `allow_writes=True` |
| `element_budget` | integer | Current `ui_element_budget` |
| `limits` | object | `max_request_bytes` (16 MiB), `max_rows` (1,000,000) |

### Settings

- `GET /api/v1/settings` returns `{"settings": [...]}`, one object per setting with exactly the listing columns of settings.md (`name`, `value`, `default`, `source`, `changeable`, `environment_variable`, `description`).
- `PUT /api/v1/settings/{name}` with `{"value": <string, number, or boolean>}` sets the session value and returns the updated row. The session is the one holding the database, shared with the notebook or CLI that started the explorer.
- `DELETE /api/v1/settings/{name}` resets it (settings.md) and returns the row.
- Errors are those of settings.md, mapped as in [Errors](#errors).

### Schema

`GET /api/v1/schema` returns the catalog and statistics of the current generation (architecture §1.5):

```json
{
  "generation": 3,
  "counts": { "nodes": "34", "edges": "78" },
  "namespaces": [ { "name": "default", "id_type": "int64", "count": "34" } ],
  "labels": [
    { "name": "Member", "count": "34",
      "properties": [ { "name": "club", "type": "dictionary", "null_count": "0", "distinct_estimate": "2" } ] }
  ],
  "relationship_types": [
    { "name": "FRIEND", "directed": false, "count": "78",
      "endpoints": [ { "source_label": "Member", "target_label": "Member" } ],
      "properties": [],
      "reciprocity": 1.0,
      "degree_histogram": [ { "min": 1, "max": 1, "count": "1" }, { "min": 2, "max": 3, "count": "15" } ] }
  ]
}
```

Counts are decimal strings (they can exceed 2^53). Property `type` uses ingest-spec.md's type names; `min` and `max` are included as strings when the statistics have them.

### Element streams

Graph-producing endpoints (`lookup`, `expand`, `sample`, `coarsen`, and `jobs/{id}/elements`) return one Arrow IPC stream of **elements**, with media type `application/vnd.apache.arrow.stream`:

| Column | Arrow type | Meaning |
| :--- | :--- | :--- |
| `kind` | dictionary (int8 → utf8) | `node`, `edge`, `more`, or `group` |
| `pid` | uint64 | Node physical ID; for `more` and `group`, a synthetic ID unique within the response's request |
| `eid` | uint64, nullable | Edge physical ID (`edge` rows from the stored graph) |
| `source`, `target` | uint64, nullable | Endpoints of `edge` rows (physical IDs, or group `pid`s in coarsened views) |
| `parent` | uint64, nullable | For `more` rows: the node whose neighbors were capped |
| `id` | utf8, nullable | Logical ID of `node` rows; the group's value for `group` rows |
| `labels` | list<utf8>, nullable | Labels of `node` rows |
| `type` | dictionary (int32 → utf8), nullable | Relationship type of `edge` rows |
| `count` | uint64, nullable | `more`: neighbors not sent; `group`: members; coarsened `edge`: edges between the two groups |
| `cursor` | utf8, nullable | `more`: opaque cursor that continues this node's neighbors in `expand` |
| `prop.<name>` | as stored | One column per requested property; null where an element lacks it |

Nodes appear before the edges that reference them. Response headers report the cap:

| Header | Meaning |
| :--- | :--- |
| `HopGraph-Element-Count` | Rows in this response |
| `HopGraph-Truncated` | `true` if the budget or a limit removed elements |
| `HopGraph-Omitted` | How many elements were removed (known exactly, or a lower bound with `HopGraph-Omitted-Exact: false`) |

**Element budget** (architecture §7.2): every graph-producing request accepts `visible_elements`, the number of elements the client already displays (default 0). The server sends at most `max(0, element_budget − visible_elements)` elements, so a client following the protocol can never be sent more than it can draw. Requests may also give a smaller `limit`. When the cap removes elements, the server keeps whole nodes before edges, and drops edges whose endpoints it didn't send.

Arrow framing rules (shared with `jobs/{id}/result`):

- IPC **stream** format, little-endian, no body compression (Arrow JS doesn't decode it); the server applies `Content-Encoding: gzip` when the request's `Accept-Encoding` allows.
- Batches of at most 65,536 rows; dictionaries may be delta-encoded across batches.
- Node, relationship, and path values in query results are structs tagged with Arrow extension types `hopgraph.node` (`pid`, `id`, `labels`, then properties), `hopgraph.relationship` (`eid`, `source`, `target`, `type`, then properties), and `hopgraph.path` (a list of alternating node and relationship structs).
- Schema metadata `hopgraph.job` carries the job ID for job results.

### Lookup, expand, sample, coarsen

**`POST /api/v1/lookup`**: `{"ids": [string], "label": name?, "properties": [name]?}`. Each ID is looked up in the namespace `label` names (architecture §1.2), or in `default`. IDs not found are counted in the header `HopGraph-Missing`. At most 10,000 IDs.

**`POST /api/v1/expand`**: neighbors of up to 1,000 nodes, the supernode cap of architecture §7.2.

| Field | Type | Default | Meaning |
| :--- | :--- | :--- | :--- |
| `nodes` | array of pid strings | required unless `cursor` | Nodes to expand |
| `cursor` | string | none | Continue one node's neighbors from a `more` row |
| `rel_types` | array of names | all | Relationship types to follow |
| `direction` | `out`, `in`, `both` | `both` | Ignored for undirected types |
| `per_node_limit` | integer, 1–10,000 | 50 | Neighbors per node before a `more` row |
| `order_by` | `{"by": "degree" \| "weight" \| "property", "property": name, "descending": bool}` | `{"by": "degree", "descending": true}` | Which neighbors come first: top-k by degree, by an edge weight property, or by a node property |
| `properties` | array of names | `[]` | Node and edge properties to include |
| `visible_elements`, `limit` | integers | 0, none | Budget ([Element streams](#element-streams)) |

Each expanded node's neighbors beyond `per_node_limit` collapse into one `more` row with `parent`, `count`, and `cursor`.

**`POST /api/v1/sample`**: `{"method": "random" | "top_degree" | "top_property", "k": int (1–100,000, default 100), "labels": [name]?, "property": name (for top_property), "random_seed": int?, "include_edges": bool (default true: edges among the sampled nodes), "properties": [...], "visible_elements": int}`.

**`POST /api/v1/coarsen`** (architecture §7.2): `{"group_by": name, "labels": [...]?, "rel_types": [...]?, "expand": string?, "properties": [...], "visible_elements": int}`. Without `expand`, it returns one `group` row per distinct value of the categorical node property `group_by` (with `count` members) and one `edge` row per pair of groups with edges between them (with `count` edges). With `expand`, it returns the members of that group and the edges among them, within the budget. `group_by` must be a `dictionary`, string, boolean, or integer property with at most 100,000 distinct values, or the request fails with `422 request_invalid`.

### Jobs

Queries, searches, algorithm runs, ingest, `materialize`, `refresh`, and exports create jobs. The creating request returns `202 Accepted` with the job object and a `Location: /api/v1/jobs/{id}` header.

| Field | Type | Meaning |
| :--- | :--- | :--- |
| `id` | string | `j_` followed by 16 base32 characters |
| `kind` | string | `query`, `search`, `algorithm`, `ingest`, `materialize`, `refresh`, `export` |
| `state` | string | `queued`, `running`, `cancelling`, then exactly one final state: `succeeded`, `failed`, `cancelled` |
| `created_at`, `started_at`, `finished_at` | strings or null | Timestamps |
| `progress` | object | `{"phase": string, "done": int, "total": int or null, "unit": "rows" \| "bytes" \| "edges" \| "iterations" \| "items"}` |
| `error` | error object or null | Set when `failed` |
| `result` | object or null | Kind-specific summary, set when `succeeded` |

Result summaries:

| Kind | `result` |
| :--- | :--- |
| `query` | `{"mode": "run" \| "explain" \| "profile", "columns": [{"name", "type"}], "row_count": int, "truncated": bool, "notifications": [{"code", "message"}]}` |
| `search` | `{"matches": int, "truncated": bool}` |
| `algorithm` | `{"mode", "stats": object, "column": name or null, "row_count": int or null}` |
| `ingest`, `materialize`, `refresh` | `{"generation": int, "report": object}` (the ingest report of architecture §2.6) |
| `export` | `{"filename", "media_type", "size": int}` |

- **Cancel**: `DELETE /api/v1/jobs/{id}` sets `cancelling` and returns the job (`202`); the engine stops at the next morsel boundary (architecture §3.3D) and the job ends `cancelled`. Cancelling a finished job returns it unchanged (`200`). A cancelled ingest leaves the previous generation untouched.
- **Retention**: the server keeps the 100 most recent jobs and their results for its lifetime, evicting the oldest finished job first; results may be held in `temp_directory`. Reading an evicted job fails with `404 job_not_found`.
- **Results**: `GET /api/v1/jobs/{id}/result` returns the rows of a `query` (`run`, `profile`) or a `stream`-mode algorithm as an Arrow stream, and the file of an `export` with `Content-Disposition: attachment`. `GET .../elements` returns the nodes and relationships appearing in a query or search result as an element stream, under the budget. `GET .../plan` returns the plan of an `explain` or `profile` query. Before the job succeeds these return `409 job_not_finished`; a job without that kind of result returns `409 result_not_available`.

### Progress events

`GET /api/v1/jobs/{id}/events` returns `text/event-stream` (the server-sent events format), read with `fetch`:

```text
id: 1
event: state
data: {"job":"j_8m2k4t9q1x7v3c5b","state":"running"}

id: 2
event: progress
data: {"job":"j_8m2k4t9q1x7v3c5b","phase":"parse","done":1048576,"total":259619239,"unit":"bytes"}

id: 3
event: state
data: {"job":"j_8m2k4t9q1x7v3c5b","state":"succeeded"}

event: end
data: {}
```

- Events: `state` (every state change), `progress` (at most 10 per second), `notification` (warnings, `{"code", "message"}`), and `end` (sent once after a final state; the server then closes the stream).
- `id` increases by one per event within a job. `?after=<id>` resumes after a dropped connection; the server keeps a job's last 1,000 events.
- A comment line (`: ping`) every 15 seconds keeps idle connections open. A request for a finished job replays its retained events and `end`.

### Queries and searches

**`POST /api/v1/queries`**:

| Field | Type | Default | Meaning |
| :--- | :--- | :--- | :--- |
| `cypher` | string | required | One statement |
| `parameters` | object | `{}` | Cypher parameters: JSON numbers become `INT64` when integral and `DOUBLE` otherwise, arrays become lists, objects become maps. Integers above 2^53 are passed as strings and cast in Cypher |
| `mode` | `run`, `explain`, `profile` | `run` | `explain` plans without running |
| `max_rows` | integer, 1–1,000,000 | 10,000 | Rows kept for `result`; beyond it `truncated` is `true` |

Write clauses (from 1.0) and generation-writing procedures follow the write rules below.

**`POST /api/v1/searches`** (architecture §7.2): `{"property": name, "op": "eq" | "prefix", "value": string | number | boolean, "labels": [name]?, "limit": int (default 1,000, max 100,000)}`. It runs as a SIMD column scan with progress and cancellation; matches are read through `GET /api/v1/jobs/{id}/elements`.

**Plans**: `GET /api/v1/jobs/{id}/plan` returns `{"plan": Operator}` with `Operator = {"operator": string, "details": object, "estimated_rows": number, "actual_rows": number?, "time_ms": number?, "children": [Operator]}`; `actual_rows` and `time_ms` are present for `profile`. The operator vocabulary is architecture §3.2's and is finalized in M3.

### Algorithms

- `GET /api/v1/algorithms` returns `{"algorithms": [...]}` with, per algorithm: `name` (e.g. `pagerank`), `procedure` (`hopgraph.algo.pagerank`), `category`, `beta` (boolean), `modes` (the modes it supports), and `config` (array of `{"name", "type", "default", "required", "description"}`), covering the common configuration of architecture §4.2.
- `POST /api/v1/algorithms/{name}/estimate` with `{"config": {...}}` returns `{"fits": bool, "memory_bytes": int, "decoded_cache_bytes": int, "output_bytes": int, "memory_limit_bytes": int, "suggestion": string or null}` without running (architecture §4.2).
- `POST /api/v1/algorithms/{name}/runs` with `{"mode": "stream" | "stats" | "mutate" | "write", "config": {...}, "column": name}` (`column` required for `mutate` and `write`) estimates first and fails synchronously with `422 memory_limit_exceeded` (with the estimate in `details`) if the run doesn't fit, so it never fails midway for memory. Otherwise it returns a job.
- `mutate` results become session columns usable by later requests' `properties` and `order_by` (architecture §4.2).

### Ingest and files

- `GET /api/v1/files?path=<absolute dir>&hidden=false` lists a server-side directory: `{"path", "parent", "entries": [{"name", "kind": "file" | "directory", "size", "modified", "bundle": bool, "format": string or null}]}`. `format` is the sniffer's container guess from the extension and magic bytes; `bundle` marks HopGraph bundles. Without `path`, it lists the server process's working directory. Entries starting with `.` appear only with `hidden=true`.
- `POST /api/v1/sniff` with `{"paths": [string], "authored": partial spec?}` returns `{"spec", "findings"}` exactly as ingest-spec.md's sniff result.
- `POST /api/v1/ingest` with `{"spec": <ingest spec>}` returns an `ingest` job. Its progress phases are those of architecture §2.5 (`parse`, `ids`, `bucket`, `build`, `columns`, `commit`).
- `POST /api/v1/materialize` with `{"column": name, "element": "node" | "edge"}` and `POST /api/v1/refresh` with `{}` return jobs.

### Write rules

Following architecture §7.1, a request that would change a bundle is allowed only when **both** hold:

1. the server was started with `allow_writes` (otherwise `403 writes_not_allowed`), and
2. the session is read-write (otherwise `403 bundle_read_only`).

These requests are: `ingest` into a bundle whose generation already holds data, algorithm runs in `write` mode, `materialize`, `refresh`, and write queries (1.0). Ingest into a temporary database or an empty bundle is always allowed. Setting session values, `mutate` runs, selections, and exports never change a bundle and are always allowed.

### Exports and selection

- `POST /api/v1/exports` with `{"format": "csv" | "parquet" | "gexf" | "graphml", "source": {"job": id} | {"selection": {}}}` exports a query result or the current selection and returns a job; the file is then read from `jobs/{id}/result`. CSV and Parquet exports of graph elements write a nodes file and an edges file, packaged as a ZIP (`application/zip`).
- `PUT /api/v1/selection` with `{"nodes": [pid string], "edges": [eid string]}` (each at most 1,000,000) replaces the selection and returns `204`. `GET /api/v1/selection` returns it with `updated_at`. `db.ui_selection()` reads the same state in-process and returns DataFrames (architecture §6.3).

### Versioning

- The path carries the major version. Within `v1`, changes are additive: new endpoints, new optional request fields, new response fields, new enum values in responses (clients treat unknown `kind`, `state`, or `code` values generically). Anything else is `v2`, served alongside `v1` for at least one minor release.
- The bundled app and server always match, so the app depends only on its own version. Third-party clients check `api_version` in `/api/v1/session`.

## Examples

Launch and first calls:

```console
$ hopgraph ui karate.hop
Explorer: http://127.0.0.1:52817/#token=Wm9xR2tVb0pQd3ZsYkR4eTNhWkVzYk5uT0dQb3FjZ2E
```

```console
$ curl -s -H 'Authorization: Bearer Wm9xR2tVb0pQd3ZsYkR4eTNhWkVzYk5uT0dQb3FjZ2E' http://127.0.0.1:52817/api/v1/session
{"api_version":"1","hopgraph_version":"0.1.0","database":{"path":"/work/karate.hop","temporary":false,"read_only":false,"empty":false,"generation":1},"allow_writes":false,"element_budget":50000,"limits":{"max_request_bytes":16777216,"max_rows":1000000}}
```

A query, its progress, and its rows (with `TOKEN` and `URL` set):

```console
$ curl -s -X POST -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
    -d '{"cypher": "MATCH (m:Member) RETURN m.id, m.club ORDER BY m.id"}' $URL/api/v1/queries
{"id":"j_8m2k4t9q1x7v3c5b","kind":"query","state":"queued","created_at":"2026-12-12T18:04:31Z","started_at":null,"finished_at":null,"progress":{"phase":"queued","done":0,"total":null,"unit":"rows"},"error":null,"result":null}
$ curl -sN -H "Authorization: Bearer $TOKEN" $URL/api/v1/jobs/j_8m2k4t9q1x7v3c5b/events
$ curl -s -H "Authorization: Bearer $TOKEN" $URL/api/v1/jobs/j_8m2k4t9q1x7v3c5b/result -o rows.arrows
```

Expanding a supernode within the budget:

```json
{ "nodes": ["33"], "direction": "both", "per_node_limit": 5, "properties": ["club"], "visible_elements": 49990 }
```

The response holds 10 elements at most (the budget of 50,000 minus 49,990 visible): node 33's five strongest neighbors and their edges cut to fit, `HopGraph-Truncated: true`, and, budget permitting, a `more` row with `count: 12` and a cursor.

A write attempt without opt-in:

```console
$ curl -s -X POST -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
    -d '{"mode": "write", "config": {}, "column": "pr"}' $URL/api/v1/algorithms/pagerank/runs
{"error":{"code":"writes_not_allowed","message":"writing algorithm results changes the bundle, and the explorer was started without write access. Restart it with hopgraph ui --allow-writes, or db.ui(allow_writes=True), or use mode 'mutate' to keep results in the session.","details":{"operation":"algorithm_write"}}}
```

## Open questions

1. **Browser uploads** (FE): the ingest screen picks server-side paths through `/files`. Dragging a file from the desktop would need an upload endpoint into `temp_directory`; decide in M6 whether it is worth the size limits and temp-space handling.
2. **Plan format** (QRY): the operator vocabulary and `details` fields are finalized with the M3 engine.
3. **Remote access** (FE, ARCH): binding a non-loopback address still uses a bearer token over plain HTTP. Should `--host` require TLS or an SSH tunnel recommendation instead? Decide before M6 ships `--host`.
4. **Result spilling** (FE, STOR): retained results of 100 jobs could be large; cap retained result bytes per server, or spill to `temp_directory` only? Decide in M6.

## Differences from architecture.md

Resolved in architecture.md by M0-43 ([#33](https://github.com/jasonsgraham/hopgraph/issues/33)); kept as the record of what changed:

| Architecture | This spec | Resolution |
| :--- | :--- | :--- |
| §7.1: "a per-session token carried in the launch URL" | Token in the URL fragment, then `Authorization: Bearer`; Host and Origin checks; no cookies | Add the mechanism to §7.1 |
| §7.1 transport: "server-sent events for progress" | SSE format read through `fetch`, with resumable event IDs | Add "read through fetch" to §7.1 |
| §7.2: budget "enforced by the server" | Per-request cap of `element_budget − visible_elements` | Add the protocol to §7.2 |
| §7.2 lists no file browser | `/files` lists server-side directories for the ingest screen | Add to §7.2's ingest screen |
| §7.1 lists no transport for graph elements | One Arrow element stream schema with `node`, `edge`, `more`, and `group` rows; Arrow extension types for node, relationship, and path values | Add to §7.1 |
