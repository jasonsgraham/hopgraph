// The measurement harness every renderer page shares. It loads a fixture, hands it to the page's
// renderer, and runs three phases:
//
// 1. Init: from the fixture in memory to the first drawn frame.
// 2. Layout: the renderer's own force layout from the same seeded random start. Every 250 ms the
//    harness reads the positions and scores the layout (see `quality`). Frames are timed
//    throughout.
// 3. Motion: the layout stopped, a scripted zoom from 1x to 4x and back for 8 s, every frame
//    timed.
//
// The result is published as `window.__result` (a promise) for scripts/measure.mjs.

export interface Fixture {
  nodes: number;
  /** Undirected edges as [src0, dst0, src1, dst1, ...], local node IDs. */
  edges: Uint32Array;
}

export interface Renderer {
  name: string;
  /** Draws the graph at `positions` (x, y per node, in [0, 1]) and resolves after the first frame. */
  init(container: HTMLElement, f: Fixture, positions: Float32Array): Promise<void>;
  /**
   * Starts the layout. The promise resolves when it ends by itself; never, for a layout that
   * runs until stopped.
   */
  startLayout(): Promise<void>;
  stopLayout(): void;
  /** Layout iterations (simulation ticks) so far. */
  iterations(): number;
  /** Current positions, x and y per node, in any frame of reference. */
  positions(): Promise<Float32Array>;
  /** Zoom factor relative to the fitted view: 1 = everything visible, 4 = 4x closer. */
  setZoom(factor: number): void;
  /** Back to the fitted view of the final layout, for the screenshot. */
  fit(): Promise<void>;
}

interface FrameStats {
  frames: number;
  seconds: number;
  fps: number;
  p50_ms: number;
  p95_ms: number;
  p99_ms: number;
  max_ms: number;
  /** Share of frame intervals over 25 ms: frames a 60 Hz display would drop. */
  over_25ms: number;
}

const SAMPLE_MS = 250;
/** Layout plateau: the score moved less than this, relatively, over the last PLATEAU_MS. */
const PLATEAU_CHANGE = 0.005;
const PLATEAU_MS = 5_000;
const MOTION_MS = 8_000;

const params = new URLSearchParams(location.search);

function rng(seed: number): () => number {
  let s = seed >>> 0;
  return () => {
    s = (s + 0x6d2b79f5) >>> 0;
    let t = s;
    t = Math.imul(t ^ (t >>> 15), t | 1);
    t ^= t + Math.imul(t ^ (t >>> 7), t | 61);
    return ((t ^ (t >>> 14)) >>> 0) / 2 ** 32;
  };
}

function median(v: Float64Array): number {
  const s = v.slice().sort();
  return s[s.length >> 1];
}

/**
 * Median edge length over median distance between random node pairs. Lower is better: linked
 * nodes sit close relative to the spread of the drawing. Scale-free, so layouts in different
 * coordinate systems compare directly.
 */
function quality(f: Fixture, pos: Float32Array, pairs: Uint32Array): number {
  const m = f.edges.length / 2;
  const step = Math.max(1, Math.floor(m / 50_000));
  const e = new Float64Array(Math.ceil(m / step));
  for (let i = 0, k = 0; i < m; i += step, k++) {
    const a = f.edges[2 * i], b = f.edges[2 * i + 1];
    e[k] = Math.hypot(pos[2 * a] - pos[2 * b], pos[2 * a + 1] - pos[2 * b + 1]);
  }
  const r = new Float64Array(pairs.length / 2);
  for (let k = 0; k < r.length; k++) {
    const a = pairs[2 * k], b = pairs[2 * k + 1];
    r[k] = Math.hypot(pos[2 * a] - pos[2 * b], pos[2 * a + 1] - pos[2 * b + 1]);
  }
  return median(e) / median(r);
}

/** Records every animation frame's timestamp until stopped. */
function frameClock() {
  const t: number[] = [];
  let on = true;
  const tick = (now: number) => {
    t.push(now);
    if (on) requestAnimationFrame(tick);
  };
  requestAnimationFrame(tick);
  return {
    stop(): FrameStats {
      on = false;
      const d = new Float64Array(t.length - 1);
      for (let i = 1; i < t.length; i++) d[i - 1] = t[i] - t[i - 1];
      const s = d.slice().sort();
      const q = (p: number) => s[Math.min(s.length - 1, Math.floor(p * s.length))];
      const seconds = (t[t.length - 1] - t[0]) / 1000;
      return {
        frames: d.length,
        seconds,
        fps: d.length / seconds,
        p50_ms: q(0.5),
        p95_ms: q(0.95),
        p99_ms: q(0.99),
        max_ms: s[s.length - 1],
        over_25ms: d.filter((x) => x > 25).length / d.length,
      };
    },
  };
}

function sleep(ms: number): Promise<void> {
  const { promise, resolve } = Promise.withResolvers<void>();
  setTimeout(resolve, ms);
  return promise;
}

function gpu(): string {
  const gl = document.createElement("canvas").getContext("webgl2");
  const ext = gl?.getExtension("WEBGL_debug_renderer_info");
  return ext ? String(gl!.getParameter(ext.UNMASKED_RENDERER_WEBGL)) : "unknown";
}

async function measure(r: Renderer) {
  const name = params.get("f") ?? "5k";
  const maxLayoutMs = Number(params.get("layoutMs") ?? 60_000);
  const raw = new Uint32Array(await (await fetch(`fixtures/lj-${name}.bin`)).arrayBuffer());
  const f: Fixture = { nodes: raw[0], edges: raw.subarray(2, 2 + 2 * raw[1]) };
  const rand = rng(42);
  const start = new Float32Array(2 * f.nodes).map(() => rand());
  const pairs = new Uint32Array(40_000).map(() => Math.floor(rand() * f.nodes));

  const container = document.getElementById("graph")!;
  const t0 = performance.now();
  await r.init(container, f, start);
  const init_ms = performance.now() - t0;
  await sleep(500);

  // Layout.
  const samples: [number, number][] = [[0, quality(f, await r.positions(), pairs)]];
  let ended = false;
  const clock = frameClock();
  const l0 = performance.now();
  r.startLayout().then(() => (ended = true));
  let end_reason = "max time";
  for (;;) {
    await sleep(SAMPLE_MS);
    const t = performance.now() - l0;
    samples.push([t, quality(f, await r.positions(), pairs)]);
    if (ended) {
      end_reason = "renderer";
      break;
    }
    const back = samples.find(([s]) => s >= t - PLATEAU_MS);
    if (t >= PLATEAU_MS && back && Math.abs(back[1] - samples[samples.length - 1][1]) <= PLATEAU_CHANGE * back[1]) {
      end_reason = "plateau";
      break;
    }
    if (t >= maxLayoutMs) break;
  }
  const layout_ms = performance.now() - l0;
  const frames_layout = clock.stop();
  r.stopLayout();
  const iterations = r.iterations();
  const final = samples[samples.length - 1][1];
  // The first sample from which the score stays within 5% of its final value.
  let settle = samples.length - 1;
  while (settle > 0 && samples[settle - 1][1] <= final * 1.05) settle--;

  // Motion.
  await sleep(500);
  const motion = frameClock();
  const m0 = performance.now();
  for (let t = 0; t < MOTION_MS; t = performance.now() - m0) {
    r.setZoom(1 + 1.5 * (1 - Math.cos((2 * Math.PI * t) / 4_000)));
    const next = Promise.withResolvers<number>();
    requestAnimationFrame(next.resolve);
    await next.promise;
  }
  const frames_motion = motion.stop();
  await r.fit();
  await sleep(1_500);

  return {
    renderer: r.name,
    fixture: name,
    nodes: f.nodes,
    edges: f.edges.length / 2,
    gpu: gpu(),
    viewport: [innerWidth, innerHeight, devicePixelRatio],
    init_ms,
    layout: {
      end_reason,
      ms: layout_ms,
      iterations,
      iterations_per_s: iterations / (layout_ms / 1000),
      quality_start: samples[0][1],
      quality_final: final,
      settle_ms: samples[settle][0],
      samples,
    },
    frames_layout,
    frames_motion,
  };
}

declare global {
  interface Window {
    __result?: Promise<unknown>;
  }
}

export function run(r: Renderer) {
  window.__result = measure(r);
}
