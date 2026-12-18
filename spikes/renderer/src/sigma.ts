// sigma.js 4 on graphology, with ForceAtlas2 in a web worker (graphology-layout-forceatlas2),
// using the settings FA2 infers for the graph's size (Barnes-Hut above 2,000 nodes).
import Graph from "graphology";
import FA2Layout from "graphology-layout-forceatlas2/worker";
import { inferSettings } from "graphology-layout-forceatlas2";
import Sigma from "sigma";
import { run } from "./harness";

const graph = new Graph({ type: "undirected" });
let sigma: Sigma | undefined;
let layout: FA2Layout | undefined;
let iterations = 0;
// The worker posts one iteration's positions per message, applied in one bulk update.
graph.on("eachNodeAttributesUpdated", () => iterations++);

run({
  name: "sigma",
  async init(container, f, pos) {
    for (let i = 0; i < f.nodes; i++) {
      graph.addNode(i, { x: pos[2 * i], y: pos[2 * i + 1], size: 2, color: "#3b6fd4" });
    }
    for (let k = 0; k < f.edges.length; k += 2) {
      graph.addEdge(f.edges[k], f.edges[k + 1], { size: 0.5, color: "rgba(110, 110, 130, 0.35)" });
    }
    sigma = new Sigma(graph, container, { settings: { renderLabels: false } });
    const drawn = Promise.withResolvers<number>();
    requestAnimationFrame(drawn.resolve);
    await drawn.promise;
  },
  startLayout() {
    layout = new FA2Layout(graph, { settings: inferSettings(graph) });
    layout.start();
    return Promise.withResolvers<void>().promise;
  },
  stopLayout() {
    layout?.kill();
  },
  iterations: () => iterations,
  async positions() {
    const out = new Float32Array(2 * graph.order);
    graph.forEachNode((n, a) => {
      out[2 * Number(n)] = a.x;
      out[2 * Number(n) + 1] = a.y;
    });
    return out;
  },
  setZoom(factor) {
    sigma!.getCamera().setState({ ratio: 1 / factor });
  },
  async fit() {
    sigma!.getCamera().setState({ x: 0.5, y: 0.5, ratio: 1, angle: 0 });
  },
});
