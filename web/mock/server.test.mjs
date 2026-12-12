// Smoke test for the mock API server: node --test mock/  (npm run mock:test)
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { after, before, describe, test } from "node:test";
import { fileURLToPath } from "node:url";
import { tableFromIPC } from "apache-arrow";
import { startServer } from "./server.mjs";

const ROOT = join(dirname(fileURLToPath(import.meta.url)), "..", "..");

function client(server) {
  const call = async (method, path, body, { token = server.token, headers = {} } = {}) => {
    const res = await fetch(server.url + path, {
      method,
      headers: { ...(token ? { Authorization: `Bearer ${token}` } : {}), ...(body !== undefined ? { "Content-Type": "application/json" } : {}), ...headers },
      body: body === undefined ? undefined : typeof body === "string" ? body : JSON.stringify(body),
    });
    const type = res.headers.get("content-type") ?? "";
    const data = type.includes("json") ? await res.json() : type.includes("arrow") ? tableFromIPC(new Uint8Array(await res.arrayBuffer())) : Buffer.from(await res.arrayBuffer());
    return { status: res.status, headers: res.headers, data };
  };
  // Reads the job's event stream until `end`, the way the app does (fetch, not EventSource).
  const events = async (id, after = 0) => {
    const res = await fetch(`${server.url}/api/v1/jobs/${id}/events?after=${after}`, { headers: { Authorization: `Bearer ${server.token}` } });
    assert.equal(res.headers.get("content-type"), "text/event-stream");
    const out = [];
    for (const block of (await res.text()).split("\n\n").filter(Boolean)) {
      const ev = Object.fromEntries(block.split("\n").filter((l) => !l.startsWith(":")).map((l) => [l.slice(0, l.indexOf(":")), l.slice(l.indexOf(":") + 2)]));
      out.push({ id: ev.id ? Number(ev.id) : null, event: ev.event, data: JSON.parse(ev.data) });
    }
    return out;
  };
  const finish = async (id) => {
    const evs = await events(id);
    return { evs, job: (await call("GET", `/api/v1/jobs/${id}`)).data };
  };
  return { call, events, finish };
}

const expectError = (r, status, code) => {
  assert.equal(r.status, status, JSON.stringify(r.data));
  assert.equal(r.data.error.code, code);
  assert.equal(typeof r.data.error.message, "string");
};

describe("mock API (read-only explorer)", () => {
  let server, api;
  before(async () => { server = await startServer(); api = client(server); });
  after(() => server.close());

  test("spec, OpenAPI document, and mock list the same operations", () => {
    const md = readFileSync(join(ROOT, "specs/web-api.md"), "utf8");
    const fromMd = [...md.matchAll(/^\| (GET|POST|PUT|DELETE) \| `([^`]+)` \|/gm)].map((m) => `${m[1]} ${m[2]}`);
    const yaml = readFileSync(join(ROOT, "specs/web-api.openapi.yaml"), "utf8");
    const fromYaml = [];
    let path = null;
    for (const line of yaml.split("\n")) {
      const p = /^ {2}(\/[^:]+):$/.exec(line);
      if (p) path = p[1];
      else if (/^\S/.test(line)) path = null;
      const m = /^ {4}(get|post|put|delete):$/.exec(line);
      if (m && path) fromYaml.push(`${m[1].toUpperCase()} /api/v1${path}`);
    }
    const sort = (a) => [...a].sort();
    assert.ok(fromMd.length >= 29, `only ${fromMd.length} operations in the spec table`);
    assert.deepEqual(sort(fromYaml), sort(fromMd));
    assert.deepEqual(sort(server.routes), sort(fromMd));
  });

  test("requests need the token, a loopback Host, and no foreign Origin", async () => {
    expectError(await api.call("GET", "/api/v1/session", undefined, { token: null }), 401, "unauthorized");
    expectError(await api.call("GET", "/api/v1/session", undefined, { token: "x".repeat(43) }), 401, "unauthorized");
    expectError(await api.call("GET", "/api/v1/session", undefined, { headers: { Origin: "http://evil.example" } }), 403, "origin_not_allowed");
    const { request } = await import("node:http");
    const status = await new Promise((ok) => {
      const req = request(server.url + "/api/v1/session", { headers: { Host: "attacker.example:80", Authorization: `Bearer ${server.token}` } }, (res) => { res.resume(); ok(res.statusCode); });
      req.end();
    });
    assert.equal(status, 403);
    const page = await fetch(server.url + "/");
    assert.equal(page.status, 200);
    assert.match(page.headers.get("content-security-policy"), /frame-ancestors/);
  });

  test("session, schema, and settings", async () => {
    const s = await api.call("GET", "/api/v1/session");
    assert.equal(s.status, 200);
    assert.equal(s.data.api_version, "1");
    assert.equal(s.data.allow_writes, false);
    assert.equal(s.headers.get("cache-control"), "no-store");
    const schema = (await api.call("GET", "/api/v1/schema")).data;
    assert.deepEqual(schema.counts, { nodes: "34", edges: "78" });
    assert.equal(schema.relationship_types[0].directed, false);
    const histTotal = schema.relationship_types[0].degree_histogram.reduce((a, b) => a + Number(b.count), 0);
    assert.equal(histTotal, 34);

    const settings = (await api.call("GET", "/api/v1/settings")).data.settings;
    assert.deepEqual(Object.keys(settings[0]), ["name", "value", "default", "source", "changeable", "environment_variable", "description"]);
    const set = await api.call("PUT", "/api/v1/settings/threads", { value: 4 });
    assert.equal(set.data.value, "4");
    assert.equal(set.data.source, "session");
    assert.equal((await api.call("DELETE", "/api/v1/settings/threads")).data.source, "default");
    expectError(await api.call("PUT", "/api/v1/settings/thread", { value: 4 }), 404, "setting_unknown");
    expectError(await api.call("PUT", "/api/v1/settings/threads", { value: "eight" }), 422, "setting_invalid_value");
    expectError(await api.call("PUT", "/api/v1/settings/threads", { value: 0 }), 422, "setting_out_of_range");
    expectError(await api.call("PUT", "/api/v1/settings/io_mode", { value: "buffered" }), 409, "setting_not_changeable");
  });

  test("a query runs as a job with progress events, Arrow rows, elements, and plans", async () => {
    const created = await api.call("POST", "/api/v1/queries", { cypher: "MATCH (m:Member) RETURN m.id, m.club" });
    assert.equal(created.status, 202);
    assert.equal(created.headers.get("location"), `/api/v1/jobs/${created.data.id}`);
    assert.match(created.data.id, /^j_[a-z2-7]{16}$/);
    const { evs, job } = await api.finish(created.data.id);
    assert.equal(job.state, "succeeded");
    assert.deepEqual(evs.map((e) => e.event).filter((e) => e !== "progress"), ["state", "state", "end"]);
    assert.ok(evs.some((e) => e.event === "progress" && e.data.done > 0));
    const ids = evs.filter((e) => e.id !== null).map((e) => e.id);
    assert.deepEqual(ids, ids.map((_, i) => i + 1));
    assert.equal((await api.events(created.data.id, ids.at(-2))).filter((e) => e.event !== "end").length, 1);

    const rows = await api.call("GET", `/api/v1/jobs/${job.id}/result`);
    assert.equal(rows.headers.get("content-type"), "application/vnd.apache.arrow.stream");
    assert.equal(rows.data.numRows, 34);
    assert.equal(job.result.row_count, 34);
    const els = await api.call("GET", `/api/v1/jobs/${job.id}/elements`);
    assert.equal(els.data.numRows, 34 + 78);
    assert.equal(els.headers.get("hopgraph-truncated"), "false");
    expectError(await api.call("GET", `/api/v1/jobs/${job.id}/plan`), 409, "result_not_available");

    const explain = await api.call("POST", "/api/v1/queries", { cypher: "MATCH (m) RETURN m", mode: "explain" });
    await api.finish(explain.data.id);
    assert.equal((await api.call("GET", `/api/v1/jobs/${explain.data.id}/plan`)).data.plan.operator, "Project");
    expectError(await api.call("GET", `/api/v1/jobs/${explain.data.id}/result`), 409, "result_not_available");
    expectError(await api.call("POST", "/api/v1/queries", { cypher: "SELEKT 1" }), 422, "cypher_syntax_error");
  });

  test("cancelling a running job ends it cancelled", async () => {
    const created = await api.call("POST", "/api/v1/queries", { cypher: "MATCH (m) /* slow */ RETURN m" });
    const early = await api.call("GET", `/api/v1/jobs/${created.data.id}/result`);
    expectError(early, 409, "job_not_finished");
    await new Promise((r) => setTimeout(r, 60));
    const cancel = await api.call("DELETE", `/api/v1/jobs/${created.data.id}`);
    assert.equal(cancel.status, 202);
    assert.equal(cancel.data.state, "cancelling");
    const { evs, job } = await api.finish(created.data.id);
    assert.equal(job.state, "cancelled");
    assert.deepEqual(evs.filter((e) => e.event === "state").map((e) => e.data.state), ["running", "cancelling", "cancelled"]);
    assert.equal((await api.call("DELETE", `/api/v1/jobs/${created.data.id}`)).status, 200);
  });

  test("the element budget caps every graph response", async () => {
    const full = await api.call("POST", "/api/v1/expand", { nodes: ["33"], per_node_limit: 5, properties: ["club"] });
    assert.equal(full.status, 200);
    const kinds = full.data.toArray().map((r) => r.kind);
    assert.equal(kinds.filter((k) => k === "more").length, 1);
    const more = full.data.toArray().find((r) => r.kind === "more");
    assert.equal(more.parent, 33n);
    assert.equal(more.count, 17n - 5n);
    const page2 = await api.call("POST", "/api/v1/expand", { cursor: more.cursor });
    assert.equal(page2.data.toArray().filter((r) => r.kind === "edge").length, 12);

    await api.call("PUT", "/api/v1/settings/ui_element_budget", { value: 100 });
    const capped = await api.call("POST", "/api/v1/expand", { nodes: ["33"], per_node_limit: 50, visible_elements: 95 });
    assert.ok(capped.data.numRows <= 5, `sent ${capped.data.numRows} elements`);
    assert.equal(capped.headers.get("hopgraph-truncated"), "true");
    assert.equal(Number(capped.headers.get("hopgraph-element-count")), capped.data.numRows);
    const sent = new Set(capped.data.toArray().filter((r) => r.kind === "node").map((r) => r.pid));
    for (const e of capped.data.toArray().filter((r) => r.kind === "edge")) assert.ok(sent.has(e.source) && sent.has(e.target));
    const none = await api.call("POST", "/api/v1/sample", { method: "random", visible_elements: 100 });
    assert.equal(none.data.numRows, 0);
    await api.call("DELETE", "/api/v1/settings/ui_element_budget");
  });

  test("lookup, samples, coarsened views, and searches", async () => {
    const look = await api.call("POST", "/api/v1/lookup", { ids: ["1", "34", "99"], properties: ["club"] });
    assert.equal(look.data.numRows, 2);
    assert.equal(look.headers.get("hopgraph-missing"), "1");
    const top = await api.call("POST", "/api/v1/sample", { method: "top_degree", k: 3 });
    assert.deepEqual(top.data.toArray().filter((r) => r.kind === "node").map((r) => r.id), ["34", "1", "33"]);
    const groups = await api.call("POST", "/api/v1/coarsen", { group_by: "club" });
    const g = groups.data.toArray();
    assert.equal(g.filter((r) => r.kind === "group").reduce((a, r) => a + Number(r.count), 0), 34);
    assert.equal(g.filter((r) => r.kind === "edge").length, 1);
    const members = await api.call("POST", "/api/v1/coarsen", { group_by: "club", expand: "Officer" });
    assert.equal(members.data.toArray().filter((r) => r.kind === "node").length, 17);
    expectError(await api.call("POST", "/api/v1/coarsen", { group_by: "pagerank" }), 400, "request_invalid");

    const search = await api.call("POST", "/api/v1/searches", { property: "club", op: "eq", value: "Mr. Hi" });
    const { job } = await api.finish(search.data.id);
    assert.equal(job.result.matches, 17);
    assert.equal((await api.call("GET", `/api/v1/jobs/${job.id}/elements`)).data.toArray().filter((r) => r.kind === "node").length, 17);
  });

  test("algorithms estimate first; writes need opt-in", async () => {
    const list = (await api.call("GET", "/api/v1/algorithms")).data.algorithms;
    assert.ok(list.some((a) => a.name === "pagerank"));
    assert.equal((await api.call("POST", "/api/v1/algorithms/pagerank/estimate", { config: {} })).data.fits, true);
    expectError(await api.call("POST", "/api/v1/algorithms/pagerank/runs", { mode: "stream", config: { max_iterations: 2000000 } }), 422, "memory_limit_exceeded");
    const run = await api.call("POST", "/api/v1/algorithms/pagerank/runs", { mode: "stream" });
    await api.finish(run.data.id);
    assert.equal((await api.call("GET", `/api/v1/jobs/${run.data.id}/result`)).data.numRows, 34);
    expectError(await api.call("POST", "/api/v1/algorithms/pagerank/runs", { mode: "write", column: "pr" }), 403, "writes_not_allowed");
    expectError(await api.call("POST", "/api/v1/ingest", { spec: { spec_version: 1, inputs: [] } }), 403, "writes_not_allowed");
    expectError(await api.call("POST", "/api/v1/algorithms/nope/estimate", {}), 404, "not_found");
  });

  test("ingest screen: files, sniff", async () => {
    const files = await api.call("GET", `/api/v1/files?path=${encodeURIComponent(join(ROOT, "web"))}`);
    assert.ok(files.data.entries.some((e) => e.name === "package.json" && e.kind === "file"));
    const sniff = await api.call("POST", "/api/v1/sniff", { paths: [join(ROOT, "web/package.json")] });
    assert.equal(sniff.data.spec.spec_version, 1);
    assert.equal(sniff.data.findings[0].confidence, "low");
    expectError(await api.call("POST", "/api/v1/sniff", { paths: ["/no/such/file.csv"] }), 422, "input_not_found");
  });

  test("exports and selection", async () => {
    assert.equal((await api.call("PUT", "/api/v1/selection", { nodes: ["0", "1", "2"], edges: ["0"] })).status, 204);
    assert.deepEqual((await api.call("GET", "/api/v1/selection")).data.nodes, ["0", "1", "2"]);
    const exp = await api.call("POST", "/api/v1/exports", { format: "csv", source: { selection: {} } });
    const { job } = await api.finish(exp.data.id);
    assert.equal(job.result.media_type, "application/zip");
    const file = await api.call("GET", `/api/v1/jobs/${job.id}/result`);
    assert.equal(file.data.subarray(0, 2).toString(), "PK");
    assert.match(file.headers.get("content-disposition"), /attachment; filename="export.zip"/);
  });

  test("request errors share one shape", async () => {
    const unknown = await api.call("POST", "/api/v1/queries", { cypher: "MATCH (m) RETURN m", rows: 5 });
    expectError(unknown, 400, "request_invalid");
    assert.equal(unknown.data.error.details.pointer, "/rows");
    expectError(await api.call("POST", "/api/v1/queries", "{not json"), 400, "request_invalid");
    expectError(await api.call("GET", "/api/v1/nope"), 404, "not_found");
    expectError(await api.call("DELETE", "/api/v1/session"), 405, "method_not_allowed");
    expectError(await api.call("GET", "/api/v1/jobs/j_aaaaaaaaaaaaaaaa"), 404, "job_not_found");
    expectError(await api.call("POST", "/api/v1/lookup", "x".repeat(16 * 1024 * 1024 + 1)), 413, "payload_too_large");
  });
});

describe("mock API (write rules)", () => {
  test("allow_writes permits writes on a read-write session, never on a read-only one", async () => {
    const rw = await startServer({ allowWrites: true });
    const ro = await startServer({ allowWrites: true, readOnly: true });
    try {
      const a = client(rw), b = client(ro);
      const run = await a.call("POST", "/api/v1/algorithms/pagerank/runs", { mode: "write", column: "pr" });
      assert.equal(run.status, 202);
      await a.finish(run.data.id);
      assert.equal((await a.call("GET", "/api/v1/session")).data.database.generation, 2);
      expectError(await b.call("POST", "/api/v1/algorithms/pagerank/runs", { mode: "write", column: "pr" }), 403, "bundle_read_only");
    } finally {
      await rw.close();
      await ro.close();
    }
  });
});
