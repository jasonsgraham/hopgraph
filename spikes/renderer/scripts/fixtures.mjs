// Cuts the spike's fixtures from the M0-20 CSR build of soc-LiveJournal1: breadth-first
// neighborhoods of one seed over the undirected view, the shape repeated explorer expansions
// produce. As in the explorer, a supernode's expansion is capped (architecture §7.2): each node
// adds at most CAP of its unseen neighbors, chosen by a fixed hash of their IDs. Each fixture is the
// longest prefix of the BFS order whose nodes plus induced edges fit its element count.
//
//   node scripts/fixtures.mjs DATA_DIR      # DATA_DIR holds csr/soc-LiveJournal1/none
//
// Writes public/fixtures/lj-<size>.bin: u32 little-endian [nodes, edges, src0, dst0, ...], with
// local node IDs in BFS order and each undirected edge once. Also public/fixtures/index.json.
import { mkdirSync, openSync, readSync, fstatSync, writeFileSync } from "node:fs";
import { join } from "node:path";

const SIZES = { "5k": 5_000, "50k": 50_000, "200k": 200_000 };
const CAP = 10;

const dir = process.argv[2];
if (!dir) {
  console.error("usage: node scripts/fixtures.mjs DATA_DIR");
  process.exit(2);
}
const build = join(dir, "csr/soc-LiveJournal1/none");

function read(path, Type) {
  const fd = openSync(path, "r");
  const bytes = fstatSync(fd).size;
  const buf = Buffer.allocUnsafe(bytes);
  for (let at = 0; at < bytes; ) at += readSync(fd, buf, at, bytes - at, at);
  return new Type(buf.buffer, buf.byteOffset, bytes / Type.BYTES_PER_ELEMENT);
}

const parts = ["out", "in"].map((p) => ({
  offsets: read(join(build, `${p}.offsets`), BigUint64Array),
  nbrs: read(join(build, `${p}.fixed`), Uint32Array),
}));
const n = parts[0].offsets.length - 1;

/** Sorted, deduplicated undirected neighbors of `u`, without `u`. */
function neighbors(u) {
  const all = [];
  for (const { offsets, nbrs } of parts) {
    for (let i = Number(offsets[u]); i < Number(offsets[u + 1]); i++) all.push(nbrs[i]);
  }
  all.sort((a, b) => a - b);
  return all.filter((v, i) => v !== u && (i === 0 || all[i - 1] !== v));
}

// The seed: the first node from 1,000 on with 40 to 60 neighbors.
let SEED_NODE = 1_000;
while (!(neighbors(SEED_NODE).length >= 40 && neighbors(SEED_NODE).length <= 60)) SEED_NODE++;

/** A fixed pseudo-random order (splitmix32-style finalizer). */
function hash(x) {
  x = Math.imul(x ^ (x >>> 16), 0x7feb352d);
  x = Math.imul(x ^ (x >>> 15), 0x846ca68b);
  return (x ^ (x >>> 16)) >>> 0;
}

const largest = Math.max(...Object.values(SIZES));
// BFS until the induced subgraph is past the largest size.
const local = new Map([[SEED_NODE, 0]]);
const order = [SEED_NODE];
const edgesAt = [0]; // induced edges among order[0..i]
let edges = 0;
for (let head = 0; head < order.length && order.length + edges <= largest; head++) {
  const fresh = neighbors(order[head]).filter((v) => !local.has(v));
  const picked = fresh
    .map((v) => [hash(v), v])
    .sort((a, b) => b[0] - a[0] || a[1] - b[1])
    .slice(0, CAP)
    .map(([, v]) => v);
  for (const v of picked) {
    local.set(v, order.length);
    order.push(v);
    // Edges from v to nodes already in the prefix.
    for (const w of neighbors(v)) if (local.has(w) && local.get(w) < local.get(v)) edges++;
    edgesAt.push(edges);
    if (order.length + edges > largest) break;
  }
}

const out = new URL("../public/fixtures/", import.meta.url).pathname;
mkdirSync(out, { recursive: true });
const index = { source: "soc-LiveJournal1", seed: SEED_NODE, cap: CAP, seedDegree: neighbors(SEED_NODE).length, graphNodes: n, fixtures: {} };
for (const [name, size] of Object.entries(SIZES)) {
  let k = 1;
  while (k < order.length && k + 1 + edgesAt[k] <= size) k++;
  const pairs = [];
  const degree = new Uint32Array(k);
  for (let i = 0; i < k; i++) {
    for (const w of neighbors(order[i])) {
      const j = local.get(w);
      if (j !== undefined && j < i) {
        pairs.push(j, i);
        degree[i]++;
        degree[j]++;
      }
    }
  }
  const m = pairs.length / 2;
  writeFileSync(join(out, `lj-${name}.bin`), new Uint32Array([k, m, ...pairs]));
  index.fixtures[name] = { nodes: k, edges: m, elements: k + m, maxDegree: Math.max(...degree) };
  console.log(name, index.fixtures[name]);
}
writeFileSync(join(out, "index.json"), JSON.stringify(index, null, 2) + "\n");
