// Mock of the explorer API (specs/web-api.md, specs/web-api.openapi.yaml) for frontend work
// before the engine exists. Deterministic fixture: Zachary's karate club (karate.json).
//
//   node mock/server.mjs [--allow-writes] [--read-only] [--port N]     (or: npm run mock)
//
// Not a reference implementation: it mimics payload shapes, auth, jobs, events, cancellation,
// the element budget, write rules, and errors, with canned data instead of an engine.

import { randomBytes, timingSafeEqual } from "node:crypto";
import { readFileSync, readdirSync, statSync, existsSync } from "node:fs";
import { createServer } from "node:http";
import { dirname, join, resolve, extname } from "node:path";
import { fileURLToPath } from "node:url";
import { crc32 } from "node:zlib";
import {
  Dictionary, Field, Float64, Int8, Int32, Int64, List, Table, Uint64, Utf8, tableToIPC, vectorFromArray,
} from "apache-arrow";

const HERE = dirname(fileURLToPath(import.meta.url));
const KARATE = JSON.parse(readFileSync(join(HERE, "karate.json"), "utf8"));
const MAX_BODY = 16 * 1024 * 1024;
const MAX_ROWS = 1_000_000;
const ARROW = "application/vnd.apache.arrow.stream";
const LABEL = "Member";
const REL = "FRIEND";

// ------------------------------------------------------------------------------------------
// Fixture graph

const NODES = KARATE.nodes;                        // {pid, id, club, community, pagerank, degree}
const EDGES = KARATE.edges;                        // {eid, source, target, weight}
const ADJ = NODES.map(() => []);                   // pid -> [{neighbor, eid}]
for (const e of EDGES) {
  ADJ[e.source].push({ neighbor: e.target, eid: e.eid });
  ADJ[e.target].push({ neighbor: e.source, eid: e.eid });
}
const NODE_PROPS = { club: "string", community: "integer", pagerank: "float64", degree: "integer" };
const EDGE_PROPS = { weight: "integer" };

// ------------------------------------------------------------------------------------------
// Errors

class ApiError extends Error {
  constructor(status, code, message, details) {
    super(message);
    Object.assign(this, { status, code, details });
  }
}
const invalid = (message, pointer) => new ApiError(400, "request_invalid", message, pointer ? { pointer } : undefined);

function checkFields(body, allowed, required = []) {
  if (body === null || typeof body !== "object" || Array.isArray(body)) throw invalid("the request body must be a JSON object");
  for (const key of Object.keys(body)) {
    if (!allowed.includes(key)) throw invalid(`unknown field '${key}'; allowed: ${allowed.join(", ")}`, `/${key}`);
  }
  for (const key of required) {
    if (!(key in body)) throw invalid(`missing required field '${key}'`, `/${key}`);
  }
}
function oneOf(value, values, field) {
  if (value !== undefined && !values.includes(value)) throw invalid(`'${field}' must be one of ${values.join(", ")}`, `/${field}`);
}
function intIn(value, min, max, field) {
  if (value !== undefined && !(Number.isInteger(value) && value >= min && value <= max)) {
    throw invalid(`'${field}' must be an integer from ${min} to ${max}`, `/${field}`);
  }
}

// ------------------------------------------------------------------------------------------
// Settings (subset of specs/settings.md that exists at the explorer's milestone)

function makeSettings() {
  const rows = [
    ["memory_limit", "12 GiB", "session", "Cap on engine allocations"],
    ["threads", "8", "call", "Worker threads for queries, ingest, and algorithms"],
    ["temp_directory", "/tmp/hopgraph", "session", "Spill files and temporary databases"],
    ["io_mode", "mmap", "open", "How bundle and attached files are read"],
    ["progress", "auto", "call", "Progress rendering"],
    ["sniff_strict", "true", "call", "Fail on low-confidence sniffer guesses"],
    ["simd_tier", "neon", "session", "Kernel tier in use"],
    ["ui_element_budget", "50000", "session", "Maximum elements sent to the explorer per view"],
  ];
  return new Map(rows.map(([name, value, changeable, description]) => [name, {
    name, value, default: value, source: "default", changeable,
    environment_variable: `HOPGRAPH_${name.toUpperCase()}`, description,
  }]));
}

function parseSetting(name, value) {
  const text = String(value).trim();
  const bad = (expected) => new ApiError(422, "setting_invalid_value",
    `invalid value '${text}' for setting '${name}': expected ${expected}.`, { setting: name });
  const integer = (min, max) => {
    if (typeof value === "boolean" || !/^-?\d+$/.test(text)) throw bad(`an integer from ${min} to ${max}`);
    const n = Number(text);
    if (n < min || n > max) {
      throw new ApiError(422, "setting_out_of_range", `${name} ${n} is outside ${min}–${max}.`, { setting: name });
    }
    return String(n);
  };
  switch (name) {
    case "threads": return integer(1, 4096);
    case "ui_element_budget": return integer(100, 1_000_000);
    case "progress": {
      const v = text.toLowerCase();
      if (!["auto", "on", "off"].includes(v)) throw bad("one of auto, on, off");
      return v;
    }
    case "sniff_strict": {
      const v = text.toLowerCase();
      if (["true", "on", "1"].includes(v)) return "true";
      if (["false", "off", "0"].includes(v)) return "false";
      throw bad("a boolean");
    }
    case "memory_limit": {
      const m = /^(\d+(?:\.\d+)?)\s*(B|KB|MB|GB|TB|KiB|MiB|GiB|TiB)?$/i.exec(text);
      if (!m) throw bad("a size such as 8GB or 8GiB");
      return `${m[1]} ${m[2] ?? "B"}`;
    }
    case "simd_tier": {
      const v = text.toLowerCase();
      if (v !== "neon" && v !== "fallback") {
        throw new ApiError(422, "setting_not_available", `simd_tier '${v}' is not supported by this CPU (detected: neon).`, { setting: name });
      }
      return v;
    }
    case "temp_directory": return resolve(text);
    default: throw bad("a value");
  }
}

// ------------------------------------------------------------------------------------------
// Arrow builders

const U64 = (v) => (v === null || v === undefined ? null : BigInt(v));

function elementTable(rows, properties) {
  const cols = {
    kind: vectorFromArray(rows.map((r) => r.kind), new Dictionary(new Utf8(), new Int8())),
    pid: vectorFromArray(rows.map((r) => U64(r.pid)), new Uint64()),
    eid: vectorFromArray(rows.map((r) => U64(r.eid)), new Uint64()),
    source: vectorFromArray(rows.map((r) => U64(r.source)), new Uint64()),
    target: vectorFromArray(rows.map((r) => U64(r.target)), new Uint64()),
    parent: vectorFromArray(rows.map((r) => U64(r.parent)), new Uint64()),
    id: vectorFromArray(rows.map((r) => r.id ?? null), new Utf8()),
    labels: vectorFromArray(rows.map((r) => r.labels ?? null), new List(new Field("item", new Utf8(), true))),
    type: vectorFromArray(rows.map((r) => r.type ?? null), new Dictionary(new Utf8(), new Int32())),
    count: vectorFromArray(rows.map((r) => U64(r.count)), new Uint64()),
    cursor: vectorFromArray(rows.map((r) => r.cursor ?? null), new Utf8()),
  };
  for (const p of properties) {
    const type = p === "pagerank" ? new Float64() : p === "club" ? new Utf8() : new Int64();
    cols[`prop.${p}`] = vectorFromArray(rows.map((r) => {
      const v = r.props?.[p];
      return v === undefined || v === null ? null : type instanceof Int64 ? BigInt(v) : v;
    }), type);
  }
  return new Table(cols);
}

function nodeRow(pid, properties) {
  const n = NODES[pid];
  return { kind: "node", pid, id: n.id, labels: [LABEL], props: Object.fromEntries(properties.map((p) => [p, n[p] ?? null])) };
}
function edgeRow(eid, properties) {
  const e = EDGES[eid];
  return { kind: "edge", pid: eid, eid, source: e.source, target: e.target, type: REL, props: Object.fromEntries(properties.map((p) => [p, e[p] ?? null])) };
}

function checkProperties(properties) {
  for (const p of properties ?? []) {
    if (!(p in NODE_PROPS) && !(p in EDGE_PROPS)) {
      throw new ApiError(404, "not_found", `unknown property '${p}'; known: ${[...Object.keys(NODE_PROPS), ...Object.keys(EDGE_PROPS)].join(", ")}.`, { property: p });
    }
  }
  return properties ?? [];
}

// Applies the element budget: nodes first, then edges whose endpoints were sent (web-api.md).
function capElements(rows, cap) {
  const nodes = rows.filter((r) => r.kind !== "edge");
  const edges = rows.filter((r) => r.kind === "edge");
  const keptNodes = nodes.slice(0, cap);
  const sent = new Set(keptNodes.filter((r) => r.kind !== "more").map((r) => r.pid));
  const room = Math.max(0, cap - keptNodes.length);
  const keptEdges = edges.filter((e) => sent.has(e.source) && sent.has(e.target)).slice(0, room);
  const kept = [...keptNodes, ...keptEdges];
  return { kept, omitted: rows.length - kept.length };
}

// ------------------------------------------------------------------------------------------
// Server

export function startServer({ port = 0, allowWrites = false, readOnly = false, token, host = "127.0.0.1" } = {}) {
  token ??= randomBytes(32).toString("base64url");
  const tokenBytes = Buffer.from(token);
  const settings = makeSettings();
  const jobs = new Map();
  let selection = { nodes: [], edges: [], updated_at: null };
  let generation = 1;
  let serverPort = 0;

  const budget = () => Number(settings.get("ui_element_budget").value);

  // ---------------- jobs
  let jobCounter = 0;
  const B32 = "abcdefghijklmnopqrstuvwxyz234567";
  const newJobId = () => {
    let n = ++jobCounter, s = "";
    for (let i = 0; i < 16; i++) { s = B32[(n * 7 + i * 13) % 32] + s; n = Math.floor(n / 2); }
    return `j_${s}`;
  };

  function createJob(kind, { steps = 5, unit = "items", phase = "run", run }) {
    const job = {
      id: newJobId(), kind, state: "queued", created_at: new Date().toISOString(), started_at: null,
      finished_at: null, progress: { phase: "queued", done: 0, total: steps, unit }, error: null, result: null,
    };
    const record = { job, events: [], listeners: new Set(), cancelRequested: false, output: null };
    jobs.set(job.id, record);
    while (jobs.size > 100) {
      const oldest = [...jobs.values()].find((r) => ["succeeded", "failed", "cancelled"].includes(r.job.state));
      if (!oldest) break;
      jobs.delete(oldest.job.id);
    }
    const emit = (event, data) => {
      const ev = { id: record.events.length + 1, event, data: { job: job.id, ...data } };
      record.events.push(ev);
      if (record.events.length > 1000) record.events.shift();
      for (const l of record.listeners) l(ev);
    };
    const setState = (state) => { job.state = state; emit("state", { state }); };
    const finish = (state) => {
      setState(state);
      job.finished_at = new Date().toISOString();
      const end = { id: record.events.length + 1, event: "end", data: {} };
      record.events.push(end);
      for (const l of record.listeners) l(end);
      record.listeners.clear();
    };
    record.cancel = () => {
      if (["succeeded", "failed", "cancelled"].includes(job.state)) return false;
      record.cancelRequested = true;
      setState("cancelling");
      return true;
    };
    let step = 0;
    const tick = () => {
      if (record.cancelRequested) return finish("cancelled");
      if (job.state === "queued") {
        job.started_at = new Date().toISOString();
        setState("running");
      }
      if (step < steps) {
        step++;
        job.progress = { phase, done: step, total: steps, unit };
        emit("progress", job.progress);
        return setTimeout(tick, 20);
      }
      try {
        const { result, output } = run();
        job.result = result;
        record.output = output ?? null;
        finish("succeeded");
      } catch (e) {
        job.error = { code: e.code ?? "internal_error", message: e.message, ...(e.details ? { details: e.details } : {}) };
        finish("failed");
      }
    };
    setTimeout(tick, 5);
    return record;
  }

  const getJob = (id) => {
    const r = jobs.get(id);
    if (!r) throw new ApiError(404, "job_not_found", `no job '${id}'; jobs are kept for the server's lifetime, at most 100 of them.`, { job: id });
    return r;
  };
  const requireFinished = (r) => {
    if (r.job.state !== "succeeded") {
      throw new ApiError(409, "job_not_finished", `job ${r.job.id} is ${r.job.state}; results are available once it has succeeded.`, { state: r.job.state });
    }
  };

  function requireWrites(operation) {
    if (!allowWrites) {
      throw new ApiError(403, "writes_not_allowed",
        `${operation} changes the bundle, and the explorer was started without write access. Restart it with hopgraph ui --allow-writes, or db.ui(allow_writes=True).`,
        { operation });
    }
    if (readOnly) {
      throw new ApiError(403, "bundle_read_only", `${operation} changes the bundle, but this session opened it read-only. Reopen it read-write.`, { operation });
    }
  }

  // ---------------- handlers
  const routes = [];
  const route = (method, pattern, handler) => {
    const keys = [];
    const re = new RegExp(`^${pattern.replace(/\{(\w+)\}/g, (_, k) => { keys.push(k); return "([^/]+)"; })}$`);
    routes.push({ method, pattern, re, keys, handler });
  };

  const sessionInfo = () => ({
    api_version: "1", hopgraph_version: "0.0.0-mock",
    database: { path: "/mock/karate.hop", temporary: false, read_only: readOnly, empty: false, generation },
    allow_writes: allowWrites, element_budget: budget(),
    limits: { max_request_bytes: MAX_BODY, max_rows: MAX_ROWS },
  });

  route("GET", "/api/v1/session", () => ({ json: sessionInfo() }));
  route("GET", "/api/v1/settings", () => ({ json: { settings: [...settings.values()] } }));
  const settingRow = (name) => {
    const row = settings.get(name);
    if (!row) {
      const near = [...settings.keys()].find((k) => k.startsWith(name.slice(0, 4)));
      throw new ApiError(404, "setting_unknown", `unknown setting '${name}'.${near ? ` Did you mean '${near}'?` : ""} List settings with GET /api/v1/settings.`, { setting: name });
    }
    if (row.changeable === "open") {
      throw new ApiError(409, "setting_not_changeable", `${name} can only be set when the session opens.`, { setting: name });
    }
    return row;
  };
  route("PUT", "/api/v1/settings/{name}", ({ params, body }) => {
    checkFields(body, ["value"], ["value"]);
    const row = settingRow(params.name);
    row.value = parseSetting(params.name, body.value);
    row.source = "session";
    return { json: row };
  });
  route("DELETE", "/api/v1/settings/{name}", ({ params }) => {
    const row = settingRow(params.name);
    Object.assign(row, { value: row.default, source: "default" });
    return { json: row };
  });

  route("GET", "/api/v1/schema", () => {
    const hist = new Map();
    for (const n of NODES) hist.set(n.degree, (hist.get(n.degree) ?? 0) + 1);
    const prop = (name, type, values) => ({
      name, type, null_count: "0", distinct_estimate: String(new Set(values).size),
      min: String(values.reduce((a, b) => (a < b ? a : b))), max: String(values.reduce((a, b) => (a > b ? a : b))),
    });
    return {
      json: {
        generation,
        counts: { nodes: String(NODES.length), edges: String(EDGES.length) },
        namespaces: [{ name: "default", id_type: "int64", count: String(NODES.length) }],
        labels: [{
          name: LABEL, count: String(NODES.length),
          properties: Object.entries(NODE_PROPS).map(([p, t]) => prop(p, t === "string" ? "dictionary" : t, NODES.map((n) => n[p]))),
        }],
        relationship_types: [{
          name: REL, directed: false, count: String(EDGES.length),
          endpoints: [{ source_label: LABEL, target_label: LABEL }],
          properties: [prop("weight", "integer", EDGES.map((e) => e.weight))],
          reciprocity: 1.0,
          degree_histogram: [...hist.entries()].sort((a, b) => a[0] - b[0]).map(([d, c]) => ({ min: d, max: d, count: String(c) })),
        }],
      },
    };
  });

  // ---------------- elements
  const elementsResponse = (rows, properties, body, extraHeaders = {}) => {
    const cap = Math.max(0, Math.min(budget() - (body.visible_elements ?? 0), body.limit ?? Infinity));
    const { kept, omitted } = capElements(rows, cap);
    return {
      arrow: tableToIPC(elementTable(kept, properties), "stream"),
      headers: {
        "HopGraph-Element-Count": String(kept.length),
        "HopGraph-Truncated": String(omitted > 0),
        "HopGraph-Omitted": String(omitted),
        ...extraHeaders,
      },
    };
  };
  const budgetFields = ["visible_elements", "limit", "properties"];
  const checkBudget = (body) => {
    intIn(body.visible_elements, 0, Number.MAX_SAFE_INTEGER, "visible_elements");
    intIn(body.limit, 1, Number.MAX_SAFE_INTEGER, "limit");
  };
  const pidOf = (s, pointer) => {
    if (typeof s !== "string" || !/^\d{1,20}$/.test(s)) throw invalid("physical IDs are decimal strings", pointer);
    const pid = Number(s);
    if (pid >= NODES.length) throw new ApiError(404, "not_found", `no node with physical ID ${s}.`, { pid: s });
    return pid;
  };

  route("POST", "/api/v1/lookup", ({ body }) => {
    checkFields(body, ["ids", "label", ...budgetFields], ["ids"]);
    checkBudget(body);
    if (!Array.isArray(body.ids) || body.ids.length < 1 || body.ids.length > 10000) throw invalid("'ids' must hold 1 to 10,000 strings", "/ids");
    if (body.label !== undefined && body.label !== LABEL) throw new ApiError(404, "not_found", `unknown label '${body.label}'; known: ${LABEL}.`);
    const properties = checkProperties(body.properties);
    const byId = new Map(NODES.map((n) => [n.id, n.pid]));
    const found = body.ids.filter((id) => byId.has(String(id)));
    return elementsResponse(found.map((id) => nodeRow(byId.get(String(id)), properties)), properties, body,
      { "HopGraph-Missing": String(body.ids.length - found.length) });
  });

  const neighborOrder = (orderBy = { by: "degree", descending: true }) => {
    const sign = orderBy.descending === false ? 1 : -1;
    const key = orderBy.by === "property" ? (a) => NODES[a.neighbor][orderBy.property]
      : orderBy.by === "weight" ? (a) => EDGES[a.eid][orderBy.property ?? "weight"]
        : (a) => NODES[a.neighbor].degree;
    return (a, b) => sign * (key(a) - key(b)) || a.neighbor - b.neighbor;
  };

  route("POST", "/api/v1/expand", ({ body }) => {
    checkFields(body, ["nodes", "cursor", "rel_types", "direction", "per_node_limit", "order_by", ...budgetFields]);
    checkBudget(body);
    oneOf(body.direction, ["out", "in", "both"], "direction");
    intIn(body.per_node_limit, 1, 10000, "per_node_limit");
    if (body.order_by) {
      checkFields(body.order_by, ["by", "property", "descending"], ["by"]);
      oneOf(body.order_by.by, ["degree", "weight", "property"], "order_by/by");
      if (body.order_by.by === "property") checkProperties([body.order_by.property]);
    }
    for (const t of body.rel_types ?? []) if (t !== REL) throw new ApiError(404, "not_found", `unknown relationship type '${t}'; known: ${REL}.`);
    const properties = checkProperties(body.properties);
    const limit = body.per_node_limit ?? 50;
    let starts;
    if (body.cursor) {
      let c;
      try { c = JSON.parse(Buffer.from(body.cursor, "base64url").toString()); } catch { throw invalid("'cursor' is not a cursor this server issued", "/cursor"); }
      starts = [{ pid: c.node, offset: c.offset, orderBy: c.order_by }];
    } else {
      if (!Array.isArray(body.nodes) || body.nodes.length < 1 || body.nodes.length > 1000) throw invalid("'nodes' must hold 1 to 1,000 physical IDs, or give 'cursor'", "/nodes");
      starts = body.nodes.map((s, i) => ({ pid: pidOf(s, `/nodes/${i}`), offset: 0, orderBy: body.order_by }));
    }
    const nodeRows = [], edgeRows = [], seen = new Set();
    let synthetic = 1_000_000;
    for (const { pid, offset, orderBy } of starts) {
      const all = [...ADJ[pid]].sort(neighborOrder(orderBy));
      const page = all.slice(offset, offset + limit);
      for (const { neighbor, eid } of page) {
        if (!seen.has(neighbor)) { seen.add(neighbor); nodeRows.push(nodeRow(neighbor, properties)); }
        edgeRows.push(edgeRow(eid, properties));
      }
      const rest = all.length - offset - page.length;
      if (rest > 0) {
        const cursor = Buffer.from(JSON.stringify({ node: pid, offset: offset + page.length, order_by: orderBy })).toString("base64url");
        nodeRows.push({ kind: "more", pid: synthetic++, parent: pid, count: rest, cursor });
      }
    }
    // Edges reference the expanded node too; it is already displayed, so count it as sent.
    for (const { pid } of starts) if (!seen.has(pid)) { seen.add(pid); nodeRows.unshift(nodeRow(pid, properties)); }
    return elementsResponse([...nodeRows, ...edgeRows], properties, body);
  });

  route("POST", "/api/v1/sample", ({ body }) => {
    checkFields(body, ["method", "k", "labels", "property", "random_seed", "include_edges", ...budgetFields], ["method"]);
    checkBudget(body);
    oneOf(body.method, ["random", "top_degree", "top_property"], "method");
    intIn(body.k, 1, 100000, "k");
    const properties = checkProperties(body.properties);
    const k = Math.min(body.k ?? 100, NODES.length);
    let order;
    if (body.method === "top_degree") order = [...NODES].sort((a, b) => b.degree - a.degree || a.pid - b.pid);
    else if (body.method === "top_property") {
      if (!body.property) throw invalid("'property' is required for method top_property", "/property");
      checkProperties([body.property]);
      order = [...NODES].sort((a, b) => b[body.property] - a[body.property] || a.pid - b.pid);
    } else {
      let seed = (body.random_seed ?? 1) >>> 0;
      const rand = () => ((seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0) / 2 ** 32);
      order = [...NODES].map((n) => [rand(), n]).sort((a, b) => a[0] - b[0]).map(([, n]) => n);
    }
    const picked = new Set(order.slice(0, k).map((n) => n.pid));
    const rows = [...picked].map((pid) => nodeRow(pid, properties));
    if (body.include_edges !== false) {
      for (const e of EDGES) if (picked.has(e.source) && picked.has(e.target)) rows.push(edgeRow(e.eid, properties));
    }
    return elementsResponse(rows, properties, body);
  });

  route("POST", "/api/v1/coarsen", ({ body }) => {
    checkFields(body, ["group_by", "labels", "rel_types", "expand", ...budgetFields], ["group_by"]);
    checkBudget(body);
    const properties = checkProperties(body.properties);
    const g = body.group_by;
    if (!(g in NODE_PROPS)) throw new ApiError(404, "not_found", `unknown node property '${g}'.`, { property: g });
    if (g === "pagerank") throw invalid(`'${g}' is a float property; group by a categorical, string, boolean, or integer property`, "/group_by");
    if (body.expand !== undefined) {
      const members = new Set(NODES.filter((n) => String(n[g]) === String(body.expand)).map((n) => n.pid));
      const rows = [...members].map((pid) => nodeRow(pid, properties));
      for (const e of EDGES) if (members.has(e.source) && members.has(e.target)) rows.push(edgeRow(e.eid, properties));
      return elementsResponse(rows, properties, body);
    }
    const values = [...new Set(NODES.map((n) => String(n[g])))].sort();
    const gid = (v) => 2_000_000 + values.indexOf(v);
    const rows = values.map((v) => ({ kind: "group", pid: gid(v), id: v, count: NODES.filter((n) => String(n[g]) === v).length }));
    const between = new Map();
    for (const e of EDGES) {
      const a = gid(String(NODES[e.source][g])), b = gid(String(NODES[e.target][g]));
      if (a === b) continue;
      const key = a < b ? `${a}-${b}` : `${b}-${a}`;
      between.set(key, (between.get(key) ?? 0) + 1);
    }
    for (const [key, count] of between) {
      const [a, b] = key.split("-").map(Number);
      rows.push({ kind: "edge", pid: a * 1000 + b, source: a, target: b, type: REL, count });
    }
    return elementsResponse(rows, properties, body);
  });

  // ---------------- queries and searches
  const KEYWORDS = /^\s*(MATCH|OPTIONAL|RETURN|WITH|UNWIND|CALL|LOAD|EXPLAIN|PROFILE)\b/i;
  const PLAN = {
    operator: "Project", details: { columns: ["m.id", "m.club"] }, estimated_rows: 34,
    children: [{ operator: "Scan", details: { label: LABEL }, estimated_rows: 34, children: [] }],
  };
  const membersTable = (rows) => new Table({
    "m.id": vectorFromArray(rows.map((n) => n.id), new Utf8()),
    "m.club": vectorFromArray(rows.map((n) => n.club), new Utf8()),
    "m.pagerank": vectorFromArray(rows.map((n) => n.pagerank), new Float64()),
  });

  route("POST", "/api/v1/queries", ({ body }) => {
    checkFields(body, ["cypher", "parameters", "mode", "max_rows"], ["cypher"]);
    oneOf(body.mode, ["run", "explain", "profile"], "mode");
    intIn(body.max_rows, 1, MAX_ROWS, "max_rows");
    if (typeof body.cypher !== "string" || !KEYWORDS.test(body.cypher)) {
      throw new ApiError(422, "cypher_syntax_error", "invalid input at line 1, column 1: expected MATCH, RETURN, WITH, UNWIND, CALL, or LOAD FROM.", { line: 1, column: 1 });
    }
    const mode = body.mode ?? "run";
    const slow = body.cypher.includes("/* slow */");
    const maxRows = body.max_rows ?? 10000;
    const record = createJob("query", {
      steps: slow ? 500 : 3, unit: "rows", phase: "execute",
      run: () => {
        const rows = mode === "explain" ? [] : NODES.slice(0, maxRows);
        return {
          result: {
            mode, columns: [{ name: "m.id", type: "string" }, { name: "m.club", type: "string" }, { name: "m.pagerank", type: "float64" }],
            row_count: rows.length, truncated: mode !== "explain" && NODES.length > maxRows, notifications: [],
          },
          output: {
            arrow: mode === "explain" ? null : tableToIPC(membersTable(rows), "stream"),
            elements: rows.map((n) => n.pid),
            plan: mode === "run" ? null : (mode === "profile" ? addActuals(PLAN) : PLAN),
          },
        };
      },
    });
    return accepted(record);
  });

  function addActuals(op) {
    return { ...op, actual_rows: op.estimated_rows, time_ms: 0.1, children: op.children.map(addActuals) };
  }

  route("POST", "/api/v1/searches", ({ body }) => {
    checkFields(body, ["property", "op", "value", "labels", "limit"], ["property", "op", "value"]);
    oneOf(body.op, ["eq", "prefix"], "op");
    intIn(body.limit, 1, 100000, "limit");
    checkProperties([body.property]);
    const record = createJob("search", {
      steps: 3, unit: "rows", phase: "scan",
      run: () => {
        const match = NODES.filter((n) => (body.op === "eq" ? String(n[body.property]) === String(body.value)
          : String(n[body.property]).startsWith(String(body.value))));
        const kept = match.slice(0, body.limit ?? 1000);
        return { result: { matches: match.length, truncated: kept.length < match.length }, output: { elements: kept.map((n) => n.pid) } };
      },
    });
    return accepted(record);
  });

  // ---------------- algorithms
  const ALGORITHMS = [
    { name: "pagerank", procedure: "hopgraph.algo.pagerank", category: "centrality", beta: false, modes: ["stream", "stats", "mutate", "write", "estimate"],
      config: [
        { name: "max_iterations", type: "integer", default: 20, required: false, description: "Iteration cap" },
        { name: "tolerance", type: "float64", default: 1e-7, required: false, description: "Convergence threshold" },
        { name: "damping", type: "float64", default: 0.85, required: false, description: "Damping factor" },
      ] },
    { name: "louvain", procedure: "hopgraph.algo.louvain", category: "community", beta: false, modes: ["stream", "stats", "mutate", "write", "estimate"],
      config: [{ name: "random_seed", type: "integer", default: null, required: false, description: "Determinism (architecture §4.1)" }] },
  ];
  const algorithm = (name) => {
    const a = ALGORITHMS.find((x) => x.name === name);
    if (!a) throw new ApiError(404, "not_found", `unknown algorithm '${name}'; list them with GET /api/v1/algorithms.`, { algorithm: name });
    return a;
  };
  const estimate = (config = {}) => {
    const huge = config.max_iterations !== undefined && config.max_iterations > 1_000_000;
    return {
      fits: !huge, memory_bytes: huge ? 64 * 2 ** 30 : 34 * 16, decoded_cache_bytes: 78 * 8, output_bytes: 34 * 8,
      memory_limit_bytes: 12 * 2 ** 30, suggestion: huge ? "Lower max_iterations or raise memory_limit." : null,
    };
  };
  route("GET", "/api/v1/algorithms", () => ({ json: { algorithms: ALGORITHMS } }));
  route("POST", "/api/v1/algorithms/{name}/estimate", ({ params, body }) => {
    algorithm(params.name);
    checkFields(body, ["config"]);
    return { json: estimate(body.config) };
  });
  route("POST", "/api/v1/algorithms/{name}/runs", ({ params, body }) => {
    const a = algorithm(params.name);
    checkFields(body, ["mode", "config", "column"], ["mode"]);
    oneOf(body.mode, ["stream", "stats", "mutate", "write"], "mode");
    if ((body.mode === "mutate" || body.mode === "write") && !body.column) throw invalid(`'column' is required for mode ${body.mode}`, "/column");
    if (body.mode === "write") requireWrites("writing algorithm results");
    const est = estimate(body.config);
    if (!est.fits) {
      throw new ApiError(422, "memory_limit_exceeded", `${a.name} needs ${est.memory_bytes} bytes but memory_limit is ${est.memory_limit_bytes}. ${est.suggestion}`, { estimate: est });
    }
    const field = a.name === "pagerank" ? "pagerank" : "community";
    const record = createJob("algorithm", {
      steps: 4, unit: "iterations", phase: a.name,
      run: () => {
        if (body.mode === "write") generation++;
        const table = new Table({
          pid: vectorFromArray(NODES.map((n) => BigInt(n.pid)), new Uint64()),
          [field]: field === "pagerank" ? vectorFromArray(NODES.map((n) => n.pagerank), new Float64())
            : vectorFromArray(NODES.map((n) => BigInt(n.community)), new Int64()),
        });
        return {
          result: { mode: body.mode, stats: { iterations: 4, node_count: NODES.length }, column: body.column ?? null, row_count: body.mode === "stream" ? NODES.length : null },
          output: { arrow: body.mode === "stream" ? tableToIPC(table, "stream") : null },
        };
      },
    });
    return accepted(record);
  });

  // ---------------- ingest and files
  route("GET", "/api/v1/files", ({ query }) => {
    const path = resolve(query.get("path") ?? process.cwd());
    const hidden = query.get("hidden") === "true";
    let names;
    try { names = readdirSync(path); } catch {
      throw new ApiError(422, "input_not_found", `cannot list '${path}': it does not exist or is not a readable directory.`, { path });
    }
    const FORMATS = { ".csv": "csv", ".tsv": "csv", ".txt": "csv", ".gz": "csv", ".jsonl": "jsonl", ".parquet": "parquet", ".arrow": "arrow", ".npy": "npy", ".npz": "npz" };
    const entries = names.filter((n) => hidden || !n.startsWith(".")).sort().flatMap((name) => {
      try {
        const st = statSync(join(path, name));
        const isDir = st.isDirectory();
        return [{
          name, kind: isDir ? "directory" : "file", size: isDir ? 0 : st.size, modified: st.mtime.toISOString(),
          bundle: isDir && existsSync(join(path, name, "MANIFEST")), format: isDir ? null : FORMATS[extname(name).toLowerCase()] ?? null,
        }];
      } catch { return []; }
    });
    return { json: { path, parent: dirname(path) === path ? null : dirname(path), entries } };
  });

  route("POST", "/api/v1/sniff", ({ body }) => {
    checkFields(body, ["paths", "authored"], ["paths"]);
    if (!Array.isArray(body.paths) || body.paths.length === 0) throw invalid("'paths' must hold at least one path", "/paths");
    for (const p of body.paths) {
      if (!existsSync(p)) throw new ApiError(422, "input_not_found", `'${p}' matches no file.`, { path: p });
    }
    const inputs = body.paths.map((p) => ({
      name: p.split("/").pop().replace(/\..*$/, ""), role: "edges", path: p, format: "csv", compression: "none", mode: "import",
      csv: { delimiter: ",", quote: "\"", escape: null, header: true, comment: [], null_tokens: [""], skip_rows: 0, ragged_rows: "error" },
      source: 0, target: 1, source_namespace: "default", target_namespace: "default", type: "EDGES", on_missing_endpoint: "create",
      properties: { include: "all", exclude: [], rename: {}, types: {}, features: {} },
    }));
    return {
      json: {
        spec: {
          spec_version: 1, inputs,
          namespaces: { default: { id_type: "int64", id_property: "id", implicit_label: "Node", dense_ids: "auto" } },
          relationship_types: { EDGES: { directed: true, duplicates: "keep" } },
          options: { reorder: "none", topology_encoding: "compressed", id_width: "auto", on_error: "fail", rejects_directory: null, allow_node_only: false },
        },
        findings: [{
          pointer: "/inputs/0/csv/header", confidence: "low",
          message: "every column is a string, so the first row may be a header or data (mock finding)",
          alternatives: [true, false], override: "inputs[0].csv.header = true",
        }],
      },
    };
  });

  const generationJob = (kind, operation, { needsWrites = true } = {}) => {
    if (needsWrites) requireWrites(operation);
    return accepted(createJob(kind, {
      steps: 6, unit: "bytes", phase: kind === "ingest" ? "parse" : kind,
      run: () => { generation++; return { result: { generation, report: { operation, mock: true } } }; },
    }));
  };
  route("POST", "/api/v1/ingest", ({ body }) => {
    checkFields(body, ["spec"], ["spec"]);
    if (body.spec?.spec_version !== 1 || !Array.isArray(body.spec?.inputs)) {
      throw new ApiError(422, "spec_invalid", "the ingest spec needs spec_version 1 and an inputs array (ingest-spec.md).", { pointer: "/spec" });
    }
    return generationJob("ingest", "ingest into a bundle that already holds data");
  });
  route("POST", "/api/v1/materialize", ({ body }) => {
    checkFields(body, ["column", "element"], ["column", "element"]);
    oneOf(body.element, ["node", "edge"], "element");
    return generationJob("materialize", "materialize");
  });
  route("POST", "/api/v1/refresh", ({ body }) => {
    checkFields(body, []);
    return generationJob("refresh", "refresh");
  });

  // ---------------- exports and selection
  route("POST", "/api/v1/exports", ({ body }) => {
    checkFields(body, ["format", "source"], ["format", "source"]);
    oneOf(body.format, ["csv", "parquet", "gexf", "graphml"], "format");
    let pids;
    if (body.source?.job) {
      const r = getJob(body.source.job);
      requireFinished(r);
      pids = r.output?.elements ?? [];
    } else if (body.source?.selection) {
      pids = selection.nodes.map(Number).filter((p) => p < NODES.length);
    } else throw invalid("'source' must be {\"job\": id} or {\"selection\": {}}", "/source");
    const record = createJob("export", {
      steps: 2, unit: "rows", phase: "write",
      run: () => {
        const set = new Set(pids);
        const edges = EDGES.filter((e) => set.has(e.source) && set.has(e.target));
        let bytes, filename, media;
        if (body.format === "csv") {
          const nodesCsv = "pid,id,club\n" + pids.map((p) => `${p},${NODES[p].id},${NODES[p].club}`).join("\n") + "\n";
          const edgesCsv = "eid,source,target,type\n" + edges.map((e) => `${e.eid},${e.source},${e.target},${REL}`).join("\n") + "\n";
          bytes = storedZip([["nodes.csv", nodesCsv], ["edges.csv", edgesCsv]]);
          [filename, media] = ["export.zip", "application/zip"];
        } else if (body.format === "graphml") {
          bytes = Buffer.from(`<?xml version="1.0" encoding="UTF-8"?>\n<graphml xmlns="http://graphml.graphdrawing.org/xmlns">\n<graph edgedefault="undirected">\n${pids.map((p) => `<node id="n${p}"/>`).join("\n")}\n${edges.map((e) => `<edge source="n${e.source}" target="n${e.target}"/>`).join("\n")}\n</graph>\n</graphml>\n`);
          [filename, media] = ["export.graphml", "application/graphml+xml"];
        } else if (body.format === "gexf") {
          bytes = Buffer.from(`<?xml version="1.0" encoding="UTF-8"?>\n<gexf xmlns="http://gexf.net/1.3" version="1.3">\n<graph defaultedgetype="undirected"><nodes>${pids.map((p) => `<node id="${p}" label="${NODES[p].id}"/>`).join("")}</nodes><edges>${edges.map((e) => `<edge id="${e.eid}" source="${e.source}" target="${e.target}"/>`).join("")}</edges></graph>\n</gexf>\n`);
          [filename, media] = ["export.gexf", "application/gexf+xml"];
        } else {
          throw new ApiError(500, "internal_error", "the mock server doesn't write Parquet; use csv, gexf, or graphml against the mock.");
        }
        return { result: { filename, media_type: media, size: bytes.length }, output: { file: { bytes, filename, media } } };
      },
    });
    return accepted(record);
  });

  const checkIds = (arr, field) => {
    if (!Array.isArray(arr) || arr.length > 1_000_000) throw invalid(`'${field}' must be an array of at most 1,000,000 physical IDs`, `/${field}`);
    arr.forEach((s, i) => { if (typeof s !== "string" || !/^\d{1,20}$/.test(s)) throw invalid("physical IDs are decimal strings", `/${field}/${i}`); });
  };
  route("GET", "/api/v1/selection", () => ({ json: selection }));
  route("PUT", "/api/v1/selection", ({ body }) => {
    checkFields(body, ["nodes", "edges"], ["nodes", "edges"]);
    checkIds(body.nodes, "nodes");
    checkIds(body.edges, "edges");
    selection = { nodes: body.nodes, edges: body.edges, updated_at: new Date().toISOString() };
    return { status: 204 };
  });

  // ---------------- job resources
  const accepted = (record) => ({ status: 202, json: record.job, headers: { Location: `/api/v1/jobs/${record.job.id}` } });
  route("GET", "/api/v1/jobs", () => ({ json: { jobs: [...jobs.values()].map((r) => r.job).reverse() } }));
  route("GET", "/api/v1/jobs/{id}", ({ params }) => ({ json: getJob(params.id).job }));
  route("DELETE", "/api/v1/jobs/{id}", ({ params }) => {
    const r = getJob(params.id);
    return { status: r.cancel() ? 202 : 200, json: r.job };
  });
  route("GET", "/api/v1/jobs/{id}/events", ({ params, query }) => ({ events: getJob(params.id), after: Number(query.get("after") ?? 0) }));
  route("GET", "/api/v1/jobs/{id}/result", ({ params }) => {
    const r = getJob(params.id);
    requireFinished(r);
    if (r.output?.file) {
      return { raw: r.output.file.bytes, headers: { "Content-Type": r.output.file.media, "Content-Disposition": `attachment; filename="${r.output.file.filename}"` } };
    }
    if (!r.output?.arrow) throw new ApiError(409, "result_not_available", `job ${r.job.id} (${r.job.kind}) has no row result.`, { kind: r.job.kind });
    return { arrow: r.output.arrow };
  });
  route("GET", "/api/v1/jobs/{id}/elements", ({ params, query }) => {
    const r = getJob(params.id);
    requireFinished(r);
    if (!r.output?.elements) throw new ApiError(409, "result_not_available", `job ${r.job.id} (${r.job.kind}) has no graph elements.`, { kind: r.job.kind });
    const visible = Number(query.get("visible_elements") ?? 0);
    const set = new Set(r.output.elements);
    const rows = [...set].map((p) => nodeRow(p, []));
    for (const e of EDGES) if (set.has(e.source) && set.has(e.target)) rows.push(edgeRow(e.eid, []));
    return elementsResponse(rows, [], { visible_elements: visible });
  });
  route("GET", "/api/v1/jobs/{id}/plan", ({ params }) => {
    const r = getJob(params.id);
    requireFinished(r);
    if (!r.output?.plan) throw new ApiError(409, "result_not_available", `job ${r.job.id} has no plan; run the query with mode explain or profile.`);
    return { json: { plan: r.output.plan } };
  });

  // ---------------- HTTP plumbing
  const send = (res, status, body, headers = {}) => {
    res.writeHead(status, { "Cache-Control": "no-store", ...headers });
    res.end(body);
  };
  const sendJson = (res, status, obj, headers = {}) =>
    send(res, status, JSON.stringify(obj), { "Content-Type": "application/json", ...headers });
  const sendError = (res, e) => {
    const err = e instanceof ApiError ? e : new ApiError(500, "internal_error", `mock server error: ${e.message}`);
    sendJson(res, err.status, { error: { code: err.code, message: err.message, ...(err.details ? { details: err.details } : {}) } });
  };

  const allowedHosts = () => new Set([`127.0.0.1:${serverPort}`, `localhost:${serverPort}`, `[::1]:${serverPort}`, `${host}:${serverPort}`]);

  // An oversized body is drained and discarded, then answered with 413: replying mid-upload
  // would reset the connection before the client reads the error.
  const readBody = (req) => new Promise((ok, fail) => {
    const chunks = [];
    let size = 0;
    req.on("data", (c) => {
      size += c.length;
      if (size <= MAX_BODY) chunks.push(c);
    });
    req.on("end", () => (size > MAX_BODY
      ? fail(new ApiError(413, "payload_too_large", `request bodies are limited to ${MAX_BODY} bytes.`))
      : ok(Buffer.concat(chunks))));
    req.on("error", fail);
  });

  const server = createServer(async (req, res) => {
    try {
      const url = new URL(req.url, "http://placeholder");
      if (!url.pathname.startsWith("/api/")) {
        if (req.method === "GET" && url.pathname === "/") {
          return send(res, 200, "<!doctype html><title>HopGraph mock API</title><p>HopGraph mock API server. The API is under /api/v1 (specs/web-api.md).</p>\n", {
            "Content-Type": "text/html; charset=utf-8",
            "Content-Security-Policy": "default-src 'self'; connect-src 'self'; img-src 'self' data: blob:; style-src 'self'; frame-ancestors 'self' http://localhost:* http://127.0.0.1:*",
          });
        }
        throw new ApiError(404, "not_found", `no page at ${url.pathname}.`);
      }
      if (!allowedHosts().has(req.headers.host ?? "")) {
        throw new ApiError(403, "host_not_allowed", `requests must address this server by its loopback address, not '${req.headers.host}'.`);
      }
      if (req.headers.origin && req.headers.origin !== `http://${req.headers.host}`) {
        throw new ApiError(403, "origin_not_allowed", `cross-origin requests from '${req.headers.origin}' are not allowed.`);
      }
      const auth = Buffer.from((req.headers.authorization ?? "").replace(/^Bearer /, ""));
      if (auth.length !== tokenBytes.length || !timingSafeEqual(auth, tokenBytes)) {
        throw new ApiError(401, "unauthorized", "missing or wrong session token; open the explorer from the launch URL printed by hopgraph ui or db.ui().");
      }
      const matches = routes.map((r) => ({ r, m: r.re.exec(url.pathname) })).filter((x) => x.m);
      if (matches.length === 0) throw new ApiError(404, "not_found", `no API endpoint ${url.pathname}.`);
      const hit = matches.find((x) => x.r.method === req.method);
      if (!hit) {
        throw new ApiError(405, "method_not_allowed", `${req.method} is not allowed on ${url.pathname}; use ${matches.map((x) => x.r.method).join(" or ")}.`);
      }
      const params = Object.fromEntries(hit.r.keys.map((k, i) => [k, decodeURIComponent(hit.m[i + 1])]));
      let body = {};
      if (req.method === "POST" || req.method === "PUT") {
        const raw = await readBody(req);
        try { body = raw.length ? JSON.parse(raw.toString("utf8")) : {}; } catch { throw invalid("the request body is not valid JSON"); }
      }
      const out = await hit.r.handler({ params, body, query: url.searchParams, req });
      if (out.events) return streamEvents(res, out.events, out.after);
      if (out.arrow) return send(res, out.status ?? 200, Buffer.from(out.arrow), { "Content-Type": ARROW, ...out.headers });
      if (out.raw) return send(res, out.status ?? 200, out.raw, out.headers);
      if (out.json === undefined) return send(res, out.status ?? 204, undefined, out.headers);
      return sendJson(res, out.status ?? 200, out.json, out.headers);
    } catch (e) {
      sendError(res, e);
    }
  });

  function streamEvents(res, record, after) {
    res.writeHead(200, { "Content-Type": "text/event-stream", "Cache-Control": "no-store", Connection: "keep-alive" });
    const write = (ev) => {
      res.write(`${ev.event === "end" ? "" : `id: ${ev.id}\n`}event: ${ev.event}\ndata: ${JSON.stringify(ev.data)}\n\n`);
      if (ev.event === "end") res.end();
    };
    for (const ev of record.events) if (ev.id > after) write(ev);
    if (res.writableEnded) return;
    const ping = setInterval(() => res.write(": ping\n\n"), 15000);
    const listener = (ev) => write(ev);
    record.listeners.add(listener);
    res.on("close", () => { clearInterval(ping); record.listeners.delete(listener); });
  }

  return new Promise((ok) => {
    server.listen(port, host, () => {
      serverPort = server.address().port;
      ok({
        url: `http://${host}:${serverPort}`,
        launchUrl: `http://${host}:${serverPort}/#token=${token}`,
        token,
        routes: routes.map((r) => `${r.method} ${r.pattern}`),
        close: () => new Promise((done) => { server.closeAllConnections(); server.close(done); }),
      });
    });
  });
}

// Minimal ZIP writer (stored entries) for CSV exports.
function storedZip(files) {
  const parts = [], central = [];
  let offset = 0;
  for (const [name, text] of files) {
    const data = Buffer.from(text), nameBuf = Buffer.from(name), crc = crc32(data);
    const local = Buffer.alloc(30);
    local.writeUInt32LE(0x04034b50, 0); local.writeUInt16LE(20, 4); local.writeUInt32LE(crc, 14);
    local.writeUInt32LE(data.length, 18); local.writeUInt32LE(data.length, 22); local.writeUInt16LE(nameBuf.length, 26);
    const cd = Buffer.alloc(46);
    cd.writeUInt32LE(0x02014b50, 0); cd.writeUInt16LE(20, 4); cd.writeUInt16LE(20, 6); cd.writeUInt32LE(crc, 16);
    cd.writeUInt32LE(data.length, 20); cd.writeUInt32LE(data.length, 24); cd.writeUInt16LE(nameBuf.length, 28); cd.writeUInt32LE(offset, 42);
    parts.push(local, nameBuf, data);
    central.push(cd, nameBuf);
    offset += 30 + nameBuf.length + data.length;
  }
  const cdBuf = Buffer.concat(central), end = Buffer.alloc(22);
  end.writeUInt32LE(0x06054b50, 0); end.writeUInt16LE(files.length, 8); end.writeUInt16LE(files.length, 10);
  end.writeUInt32LE(cdBuf.length, 12); end.writeUInt32LE(offset, 16);
  return Buffer.concat([...parts, cdBuf, end]);
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const args = process.argv.slice(2);
  const portArg = args.indexOf("--port");
  const { launchUrl } = await startServer({
    port: portArg >= 0 ? Number(args[portArg + 1]) : Number(process.env.PORT ?? 0),
    allowWrites: args.includes("--allow-writes"),
    readOnly: args.includes("--read-only"),
    token: process.env.HOPGRAPH_MOCK_TOKEN,
  });
  console.log(`HopGraph mock API: ${launchUrl}`);
}
