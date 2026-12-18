// cosmos.gl 3: force simulation and rendering both on the GPU (WebGL 2 through luma.gl), with
// its default simulation settings.
import { Graph } from "@cosmos.gl/graph";
import { run } from "./harness";

let graph: Graph | undefined;
let ticks = 0;
let fitted = 1;
let ended = Promise.withResolvers<void>();

run({
  name: "cosmos",
  async init(container, f, pos) {
    graph = new Graph(container as HTMLDivElement, {
      backgroundColor: "#ffffff",
      pointDefaultColor: "#3b6fd4",
      pointDefaultSize: 4,
      linkDefaultColor: [110 / 255, 110 / 255, 130 / 255, 0.35],
      linkDefaultWidth: 0.5,
      transitionDuration: 0,
      fitViewOnInit: false,
      renderHoveredPointRing: false,
      attribution: "",
      randomSeed: 42,
      onSimulationTick: () => ticks++,
      onSimulationEnd: () => ended.resolve(),
    });
    await graph.ready;
    graph.setPointPositions(pos);
    graph.setLinks(new Float32Array(f.edges));
    graph.render(0, 0);
    graph.fitView(0);
    const drawn = Promise.withResolvers<number>();
    requestAnimationFrame(drawn.resolve);
    await drawn.promise;
    fitted = graph.getZoomLevel();
  },
  startLayout() {
    // `render(0)` in init ends a one-frame simulation; only the end after `start()` counts.
    ended = Promise.withResolvers<void>();
    ticks = 0;
    graph!.start();
    return ended.promise;
  },
  stopLayout() {
    graph!.pause();
    graph!.fitView(0);
    fitted = graph!.getZoomLevel();
  },
  iterations: () => ticks,
  positions: () => graph!.getPointPositionsAsync(),
  setZoom(factor) {
    graph!.setZoomLevel(fitted * factor, 0);
  },
  async fit() {
    graph!.fitView(0);
  },
});
