# 0007: Graph renderer

- **Status**: accepted
- **Date**: 2026-12-21
- **Owner**: FE; sign-off: ARCH (Jason Graham)
- **Issue**: #31 (M0-41); evidence from #19 (M0-23)

## Context

The explorer draws up to `ui_element_budget` elements (default 50,000) with a GPU force layout (architecture §7.2), inside a 2 MB compressed asset budget (§7.3), under licenses compatible with Apache-2.0 (decision 0001). PLAN's criterion: frame rate at 50k elements, bundle size, license.

## Options

| Option | Summary | Pros | Cons |
| :--- | :--- | :--- | :--- |
| sigma.js + graphology, ForceAtlas2 worker | WebGL renderer with a CPU layout | Renders labels; half the bundle; mature | 26 fps and 98% dropped frames zooming at 50k on an Intel HD 4000; layout takes 10–23 s at 50k |
| **cosmos.gl** (`@cosmos.gl/graph`, MIT) | WebGL renderer with a GPU force layout | 60 fps at 50k and 200k on both machines; settles in 1–3 s; flat typed arrays fit Arrow batches | No labels (needs an overlay); drops frames on a weak GPU while the layout runs; the older `@cosmograph/cosmos` package is CC-BY-NC |

## Measurements

[`spikes/renderer`](../spikes/renderer/README.md), spike measurements in Chrome on `ref-mac` (M2) and `pop-os` (Intel HD 4000), commit `5302064`. Raw results: `spikes/renderer/results/ref-mac/`, `pop-os/`, `bundle.json`.

| Metric | sigma.js | cosmos.gl |
| :--- | ---: | ---: |
| Zooming at 50k, HD 4000: fps (dropped frames) | 26 (98%) | **60 (0%)** |
| Zooming at 200k, M2 | 33 fps (78%) | **60 fps (0%)** |
| Layout settles at 50k, M2 / HD 4000 | 10.5 s / 22.6 s | **1.0 s / 1.4 s** |
| Layout at 200k | not settled at 60 s | **1.1 s / 3.0 s** |
| During layout at 50k, HD 4000 | **47 fps** | 43 fps |
| Bundle added, gzip | **113 KB** (5.4% of budget) | 217 KB (10.3%) |

## Decision

**cosmos.gl, the MIT package `@cosmos.gl/graph`, pinned**, behind a renderer interface in the web app like the spike's `Renderer`. It is the only candidate that holds 60 fps at the default budget on a 2012 integrated GPU, and the only GPU layout, as §7.2 asks. Conditions:

- Depend on `@cosmos.gl/graph` only, never `@cosmograph/cosmos`; ship the bundle's third-party notices (d3-ease BSD-3-Clause; DOMPurify under Apache-2.0).
- Run the layout on newly added elements only, with existing positions pinned.
- Build labels as an overlay and measure it at the budget before M6.
- Keep sigma.js as the fallback behind the same interface.
- Pin the frame rate in tests and benchmarks: the layout steps once per animation frame.

## Consequences and doc changes

- [x] architecture.md §7.3: names the renderer and the fallback
- [x] PLAN.md M0 decisions table: links this record
- [ ] M6: label overlay and incremental expansion measured at the budget on the HD 4000
- [ ] `web/`: a license check that rejects CC-BY-NC packages
