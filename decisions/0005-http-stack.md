# 0005: HTTP stack

- **Status**: accepted
- **Date**: 2026-12-21
- **Owner**: INFRA; sign-off: ARCH (Jason Graham)
- **Issue**: #31 (M0-41); evidence from #20 (M0-24)

## Context

`hopgraph ui` and `db.ui()` run an HTTP server inside the process that holds the database (architecture §7.1): JSON control, Arrow IPC result streams, server-sent progress events, and cancellation, under the web API contract (`specs/web-api.md`). PLAN's criterion: binary size and dependency count.

## Options

| Option | Summary | Pros | Cons |
| :--- | :--- | :--- | :--- |
| Hand-written on `std` (httparse) | Thread per connection | Smallest | HTTP/1.1 edge cases found one by one (a 413 needs a half-close and drain) |
| tiny_http | Small synchronous server | Small | Unmaintained since 2023; events need a bypass; a closed client is noticed 30 s late; two threads per connection |
| **hyper 1 + hyper-util** | Maintained HTTP implementation on tokio | Edge cases handled; immediate disconnect detection; two threads for any number of streams | Needs a tokio runtime thread |
| axum | Framework on hyper | Typed SSE | +400 KB and five crates over hyper for routing the server barely uses; its body limit reads the body first |

## Measurements

[`spikes/http`](../spikes/http/README.md), spike measurements on `ref-mac` (M2) with `pop-os` in brackets, commit `387d406`. Raw results: `spikes/http/results/build-ref-mac.jsonl`, `ref-mac.jsonl`, `pop-os.jsonl`.

| Metric | std | tiny_http | hyper | axum |
| :--- | ---: | ---: | ---: | ---: |
| Binary added, standalone | **+291 KB** | +545 KB | +652 KB | +871 KB |
| Binary added on top of object_store (decision 0006) | +238 KB | +507 KB | **+405 KB** | +808 KB |
| Crates added on top of object_store | +0 | +4 | **+1** | +6 |
| Closed client noticed, pings every 15 s | 0.06 ms | **30,011 ms** | 0.14 ms | 0.07 ms |
| Threads at 200 open event streams | 202 | 403 | **2** | **2** |
| 413 for a declared 100 MiB body | 0.1 ms | 0.3 ms | 0.1 ms | none in 10 s |
| Small JSON request, keep-alive | 29 µs [88] | 67 µs [186] | 28 µs [76] | 27 µs [130] |

## Decision

**hyper 1 with hyper-util**, on a single-threaded tokio runtime in a dedicated thread, with a small hand-written router over the contract's roughly 25 endpoints and a `Content-Length` check before reading a body. With object_store chosen for remote I/O (decision 0006), tokio and hyper are already in the binary, so the server adds 405 KB and one crate. Engine work never runs on the runtime thread: jobs run on the morsel scheduler (decision 0003), and response bodies pull from them through a bounded channel.

## Consequences and doc changes

- [x] architecture.md §7.1: names the stack and the runtime thread
- [x] PLAN.md M0 decisions table: links this record
- [ ] M6: `hopgraph-server` on hyper; the spike's conformance tests (disconnects, 413, event lateness) move into its test suite
