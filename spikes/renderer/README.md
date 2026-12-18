# Spike: graph renderer (M0-23)

[#19](https://github.com/jasonsgraham/hopgraph/issues/19). This spike picks the explorer's renderer (PLAN M0, decision "Graph renderer"; architecture §7.2–7.3). The candidates are sigma.js and cosmos, compared at 5,000 and 50,000 elements on laptop integrated GPUs. The criteria are frame rate, layout time, bundle size, and license. A 200,000-element case shows the headroom above the default budget of 50,000 visible elements. The spike feeds M0-41. Per [spikes/README.md](../README.md), none of this code is carried into `web/` unless a decision record says so.

## Candidates

| | sigma.js | cosmos.gl |
| :--- | :--- | :--- |
| **Version** | sigma 4.1.2 on graphology 0.26 | `@cosmos.gl/graph` 3.6.2 on luma.gl 9.3 |
| **Rendering** | WebGL 2 | WebGL 2 |
| **Layout** | ForceAtlas2 in a web worker (`graphology-layout-forceatlas2` 0.10.1), on the CPU, with the settings FA2 infers for the graph's size (Barnes-Hut above 2,000 nodes) | Its own force simulation on the GPU, one step per rendered frame, with default settings |
| **Code** | [`src/sigma.ts`](src/sigma.ts) | [`src/cosmos.ts`](src/cosmos.ts) |

Both pages share [`src/harness.ts`](src/harness.ts). Nodes are drawn without labels in both.

**License warning**: cosmos's previous package, `@cosmograph/cosmos` (2.x), is now licensed **CC-BY-NC-4.0**, which forbids commercial use. Only `@cosmos.gl/graph` is MIT.

## Method

- **Fixtures** ([`scripts/fixtures.mjs`](scripts/fixtures.mjs)): breadth-first neighborhoods in soc-LiveJournal1, the shape repeated explorer expansions produce.
  - The seed is node 1004, the first node from 1,000 on with 40 to 60 neighbors (it has 42).
  - As in the explorer, expansion is capped: each node adds at most 10 unseen neighbors (architecture §7.2).
  - Each fixture is the longest BFS prefix whose nodes plus induced edges fit its element count:

  | Fixture | Nodes | Edges | Elements |
  | :--- | ---: | ---: | ---: |
  | 5k | 1,170 | 3,802 | 4,972 |
  | 50k | 8,307 | 41,689 | 49,996 |
  | 200k | 24,822 | 175,052 | 199,874 |

- **Runs** ([`scripts/measure.mjs`](scripts/measure.mjs)): each run is a fresh page in Chrome with GPU rendering, with vsync on at 60 Hz, as a user's browser runs. Each renderer and fixture runs twice; the tables show the mean of the two runs.
  - **ref-mac**: M2, integrated GPU (ANGLE on Metal), Chrome for Testing 159, viewport 1440 × 900 at 2×.
  - **pop-os**: i5-3210M laptop with **Intel HD 4000** graphics (2012), Chrome 149 headless through Mesa (`--use-angle=gl-egl`), viewport 1366 × 768 at 1×.
- **What the harness measures** ([`src/harness.ts`](src/harness.ts)):
  - **Init**: from the fixture in memory to the first drawn frame.
  - **Layout**: both renderers start from the same seeded random positions. Every 250 ms the harness reads the positions and scores the layout as the *median edge length over the median distance between random node pairs*. A random layout scores about 1.0; lower means linked nodes sit closer relative to the drawing's spread. The layout stops when its score moved under 0.5% in 5 s, or after 60 s. The **settle time** is when the score comes within 5% of its final value and stays there.
  - **Frame rate**: every `requestAnimationFrame` interval, both during the layout and over an 8-second scripted zoom (1× to 4× and back) on the finished layout. A frame over 25 ms is one a 60 Hz display drops.
- **Bundle** ([`scripts/bundle.mjs`](scripts/bundle.mjs)): the gzip size of every chunk each page loads, dynamic imports included, minus a baseline page with the harness alone. The licenses come from every package with a module in those chunks.
- **Raw results**: [`results/`](results/). The `vsync/` runs are the ones reported. The `uncapped/` runs (vsync and Chrome's frame-rate limit off) are kept for finding 6 only. Without vsync, an animation frame doesn't wait for the GPU to finish the previous one, so those frame rates overstate what a display shows.
- **One failure**: in the uncapped pass on pop-os, cosmos at 200k couldn't create a WebGL context after sigma's 200k run in the same browser. It ran normally in a fresh browser (`results/pop-os/uncapped/retry-cosmos-200k.jsonl`).

## Results

### ref-mac (M2)

| Fixture | Renderer | Init | Layout settles in | Layout steps/s | Final score | FPS during layout | FPS while zooming (p95 frame) | Dropped frames while zooming |
| :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 5k | sigma | 98 ms | 0.8 s | 214 | 0.119 | 60 | 60 (17 ms) | 0% |
| | cosmos | 312 ms | 1.8 s | 60 | **0.105** | 60 | 60 (17 ms) | 0% |
| 50k | sigma | 183 ms | 10.5 s | 25 | 0.138 | 56 | 60 (17 ms) | 0% |
| | cosmos | 203 ms | **1.0 s** | 59 | **0.109** | 59 | 60 (17 ms) | 0% |
| 200k | sigma | 557 ms | 43.6 s, not settled at 60 s | 3 | 0.165 | 54 | **33 (50 ms)** | **78%** |
| | cosmos | 242 ms | **1.1 s** | 60 | **0.117** | 60 | 60 (17 ms) | 0% |

### pop-os (Intel HD 4000)

| Fixture | Renderer | Init | Layout settles in | Layout steps/s | Final score | FPS during layout (dropped) | FPS while zooming (p95 frame) | Dropped frames while zooming |
| :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 5k | sigma | 528 ms | 3.3 s | 37 | 0.124 | 60 (0%) | 60 (17 ms) | 0% |
| | cosmos | 687 ms | **1.6 s** | 60 | **0.105** | 60 (0%) | 60 (17 ms) | 0% |
| 50k | sigma | 790 ms | 22.6 s | 9 | 0.140 | 47 (24%) | **26 (50 ms)** | **98%** |
| | cosmos | 612 ms | **1.4 s** | 42 | **0.108** | 43 (36%) | **60 (17 ms)** | **0%** |
| 200k | sigma | 2,249 ms | 51 s, not settled at 60 s | 2 | 0.179 | 23 (18%) | **7 (167 ms)** | **95%** |
| | cosmos | 779 ms | **3.0 s** | 19 | **0.117** | 19 (85%) | **60 (17 ms)** | **0%** |

Final layouts at 50k and 200k: [`results/layouts/`](results/layouts/).

### Bundle and license

| | sigma.js | cosmos.gl |
| :--- | ---: | ---: |
| Added to the bundle, gzip (minified) | 113 KB (459 KB) | 217 KB (817 KB) |
| Share of the explorer's 2 MB budget | 5.4% | 10.3% |
| Packages in the bundle | 5 | 26 |
| Licenses | MIT (sigma, graphology, graphology-utils, FA2, events) | MIT (cosmos.gl, luma.gl, probe.gl, math.gl, gl-matrix, gl-bench, random, seedrandom); ISC (d3 modules); BSD-3-Clause (d3-ease); MPL-2.0 OR Apache-2.0 (DOMPurify) |
| Upstream | Since 2012; the sigma.js and graphology teams | Cosmograph's authors, in the `cosmosgl` GitHub organization; two npm maintainers |

[`results/bundle.json`](results/bundle.json) lists every package and its version.

## Findings

1. **At the default budget, only cosmos stays smooth on a weak GPU.**
   - **pop-os (HD 4000), 50k**: sigma zooms at 26 fps and drops 98% of frames. cosmos holds 60 fps with no drops, and still does at 200k.
   - **ref-mac (M2)**: both hold 60 fps at 50k. At 200k, sigma falls to 33 fps (78% dropped) while cosmos stays at 60.
   - **5k**: both are smooth on both machines.
2. **cosmos's GPU layout is 10–16× faster at 50k and the only one that finishes at 200k.**
   - **50k**: it settles in 1.0 s (M2) and 1.4 s (HD 4000), against 10.5 s and 22.6 s for ForceAtlas2.
   - **200k**: it settles in 1.1 s and 3.0 s. ForceAtlas2 manages 2–3 iterations per second and hasn't settled after 60 s.
   - **Quality**: on the score, cosmos's layouts are also tighter at every size (0.105–0.117 against 0.119–0.179). That is one measure of quality; the screenshots in `results/layouts/` show both styles.
   - **5k on the M2**: ForceAtlas2 settles first (0.8 s against 1.8 s). The explorer's expected interaction is under 5,000 elements (PLAN target "UI: expand to ≤ 5,000 elements ≤ 200 ms"), so at that size layout time favors neither.
3. **While its layout runs, cosmos costs frames on a weak GPU.**
   - On the HD 4000 it renders 43 fps during the layout at 50k (36% dropped) and 19 fps at 200k (85%), because every frame also runs a simulation step. sigma's worker layout drops fewer frames there (24% and 18%).
   - The layout runs for 1.4–3 s. The explorer should start it on new elements only, and pin existing positions.
4. **sigma costs half the bundle.** It adds 113 KB gzip against 217 KB for cosmos (luma.gl, d3-zoom and its d3 dependencies, gl-bench, DOMPurify). Either fits the 2 MB budget with room for Arrow JS and the app.
5. **Both licenses work for an Apache-2.0 project, with one trap.**
   - Every bundled package is under a permissive license.
   - DOMPurify is dual-licensed: take Apache-2.0.
   - d3-ease's BSD-3-Clause notice must ship with the third-party notices.
   - The trap is `@cosmograph/cosmos`, the package name in most older documentation, which is CC-BY-NC-4.0. The dependency must be `@cosmos.gl/graph` (MIT), pinned.
6. **cosmos's layout runs on the render loop.**
   - **Speed follows the display**: one simulation step per animation frame means it runs twice as fast on a 120 Hz display. With frame limiting off, it ran 385 steps per second at 5k on the M2 and settled in 0.25 s.
   - **It stops in a background tab**, which pauses animation frames. ForceAtlas2's worker keeps going.
   - **Neither matters for an interactive view**, but tests and benchmarks must pin the frame rate.
7. **What cosmos lacks and the explorer needs**:
   - **No text labels**: labels need an HTML or canvas overlay. cosmos provides the positions for one (`getSampledPointPositionsMap()`, `trackPointPositionsByIndices()`). sigma renders labels itself.
   - **Positions are flat arrays by index**: `Float32Array` positions, colors, and sizes by point index, with no graph model. That fits Arrow columns from the server (§7.1) better than graphology's object per node, but the app owns the ID-to-index mapping.
   - **Not measured**: neither the label overlay's cost nor incremental expansion (appending points and pinning old ones).

## Recommendation for M0-41

| Decision | Recommendation | Evidence |
| :--- | :--- | :--- |
| Graph renderer | **cosmos.gl (`@cosmos.gl/graph`, MIT), pinned**, behind a renderer interface in the web app like this spike's [`Renderer`](src/harness.ts) | It is the only one that holds 60 fps at the 50,000-element budget on a 2012 integrated GPU (finding 1). It is the GPU force layout architecture §7.2 asks for, settling in 1–3 s where ForceAtlas2 takes 10–50 s or doesn't settle (finding 2). It feeds from flat typed arrays like the Arrow batches the server sends (finding 7). Its bundle cost of 217 KB, or 10% of the budget, is affordable (finding 4) |
| Conditions | Use the MIT package only, and record the bundle's notices (finding 5). Run the layout only on newly added elements, with existing positions pinned (finding 3). Build labels as an overlay and measure it at the budget before M6 (finding 7). Keep sigma.js as the fallback behind the same interface: it renders labels itself and is half the size, but drops to 26 fps at 50k on the HD 4000 | Findings 3, 5, 7 |

## Use

```console
$ npm ci
$ node scripts/fixtures.mjs $HOPGRAPH_DATA          # needs csr/soc-LiveJournal1/none (M0-20)
$ npm run build
$ node scripts/bundle.mjs > results/bundle.json
$ npx @puppeteer/browsers install chrome@stable --path .cache
$ node scripts/measure.mjs --chrome .cache/chrome/…/Google\ Chrome\ for\ Testing --out results/ref-mac/vsync --vsync
$ node scripts/measure.mjs --chrome /usr/bin/google-chrome --out results/pop-os/vsync --vsync \
    --flag=--use-angle=gl-egl --width 1366 --height 768 --scale 1          # Linux, Mesa
```

Without `--use-angle=gl-egl`, headless Chrome on Linux has no WebGL 2 at all, so neither renderer can run.
