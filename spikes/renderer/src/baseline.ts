// The harness with no renderer: the bundle-size baseline that the renderers' sizes are net of.
import { run } from "./harness";

run({
  name: "baseline",
  async init() {},
  startLayout: async () => {},
  stopLayout() {},
  iterations: () => 0,
  positions: async () => new Float32Array(),
  setZoom() {},
  async fit() {},
});
