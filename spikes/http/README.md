# Spike: HTTP stack (M0-24)

[#20](https://github.com/jasonsgraham/hopgraph/issues/20). This spike picks the HTTP stack for `hopgraph-server`, the in-process server behind the web explorer (PLAN M0, decision "HTTP stack"; architecture §7.1; [specs/web-api.md](../../specs/web-api.md)). The question is a minimal embedded server against an async framework. The criteria are the binary-size delta, the dependency count, and support for streaming and server-sent events. It feeds M0-41. Per [spikes/README.md](../README.md), none of this code is carried into `crates/` unless a decision record says so.

## Candidates

All four serve the same application ([`src/app.rs`](src/app.rs)):

- **Checks**: Host, Origin, and a constant-time bearer-token check, in that order, each with its error code.
- **An asset** with the contract's Content-Security-Policy, served without a token.
- **A JSON endpoint.**
- **A streamed binary body**, chunked and optionally gzip-compressed, standing in for Arrow IPC.
- **A server-sent event job stream**, with numbered events, `?after=` resume, an `end` event, and a ping after a quiet interval.
- **A POST with a 1 MiB body limit** (413 `request_too_large`).

Streamed bodies are pulled, so a slow reader slows the producer.

| Server | Code | Lines (after `rustfmt`) | How |
| :--- | :--- | ---: | :--- |
| **std** | [`src/srv_std.rs`](src/srv_std.rs) | 254 | Hand-written on `std::net` and `httparse` 1.10: a thread per connection, keep-alive, chunked responses |
| **tiny_http** | [`src/srv_tiny.rs`](src/srv_tiny.rs) | 192 | tiny_http 0.12, with each request answered on its own thread |
| **hyper** | [`src/srv_hyper.rs`](src/srv_hyper.rs) | 203 | hyper 1.13 with hyper-util 0.1, with no framework. A connection task per client runs on a single-threaded tokio runtime in one thread of its own |
| **axum** | [`src/srv_axum.rs`](src/srv_axum.rs) | 175 | axum 0.8 on the same kind of runtime: the checks as middleware, `DefaultBodyLimit`, and axum's `Sse` response with `KeepAlive` |

The application module is 319 lines and is shared, so the line counts compare only the HTTP layer.

## Method

- **Conformance** ([`src/tests.rs`](src/tests.rs), `cargo test`, run in CI on Linux and macOS): eight tests run against every server through a raw-socket client ([`src/client.rs`](src/client.rs)), so no client library hides what the server sends:
  - the request checks and their order;
  - the CSP and `no-store` headers;
  - plain and gzip bodies arriving whole;
  - event numbering and resume;
  - pings on an idle stream;
  - the body limit;
  - keep-alive;
  - a closed client ending its event stream.

  All four pass.
- **Behavior** (`http-spike bench --server S`, [`results/`](results/)):
  - **Throughput**: a 1 GiB body, median of 3.
  - **Event timing**: ten events 100 ms apart. The figure is the worst lateness against the schedule.
  - **Disconnect detection**: the client reads the first event or chunk, then closes. The figure is the time until the server drops the stream. Three cases: events every 500 ms; a stream with only a ping every 15 s; and a body stream.
  - **Backpressure**: the client stops reading a large body for 2 s. The figure is how far the producer runs ahead.
  - **Body limit**: the client declares a 100 MiB body, sends 64 KiB of it, and waits up to 10 s for the 413.
  - **Concurrency**: 200 event streams open at once. The figures are the process's threads and resident memory.
  - **Request latency**: 2,000 small JSON requests, on one keep-alive connection and on a new connection each.
- **Build** ([`measure-build`](measure-build), [`results/build-ref-mac.jsonl`](results/build-ref-mac.jsonl)): each server alone, then each on top of `object_store` 0.14 with its S3 and HTTP clients. That base is M0-25's leading candidate, and it already links tokio, hyper, and reqwest.
  - **Size**: the stripped release binary (thin LTO, one codegen unit, as in the workspace), minus a baseline built without any server. The baseline links the same application, client, and benchmark code.
  - **Crates**: unique crates in `cargo tree`.
  - **Build time**: from clean in a fresh target directory, and after touching the spike's source.
- **Machines**: ref-mac (M2, macOS 26.7, Rust 1.100.1) and pop-os (i5-3210M, Linux), 2026-12-18.

## Results

### Size, dependencies, build time (ref-mac)

| | std | tiny_http | hyper | axum |
| :--- | ---: | ---: | ---: | ---: |
| **Standalone**: binary added (stripped) | **+291 KB** | +545 KB | +652 KB | +871 KB |
| Crates added, linked (all, incl. build and proc-macro) | **+1** (+1) | +5 (+5) | +15 (+15) | +32 (+37) |
| Clean build of the binary (baseline 5.3 s) | **5.9 s** | 7.0 s | 9.6 s | 14.7 s |
| **On top of object_store** (5.9 MB, 115 linked crates): binary added | **+238 KB** | +507 KB | +405 KB | +808 KB |
| Crates added, linked | **+0** | +4 | +1 | +6 |

### Behavior (ref-mac; pop-os in brackets)

| | std | tiny_http | hyper | axum |
| :--- | ---: | ---: | ---: | ---: |
| Conformance tests | 8/8 | 8/8 (with a workaround, finding 2) | 8/8 | 8/8 |
| Throughput, 1 GiB body, limited by the test client (MB/s) | 396 [442] | 381 [430] | 448 [552] | 450 [537] |
| Events delivered as written: worst lateness (ms) | 16 [40] | 44 [1] | 22 [14] | 24 [11] |
| **Closed client noticed**, events every 500 ms | 0.04 ms [0.07] | **1,010 ms** [1,000] | 0.07 ms [0.17] | 0.11 ms [0.20] |
| **Closed client noticed**, pings every 15 s only | 0.06 ms [0.12] | **30,011 ms** [30,000] | 0.14 ms [0.24] | 0.07 ms [0.26] |
| Closed client noticed, body stream | 1.3 ms [0.2] | 0.8 ms [0.2] | 0.2 ms [1.3] | 4.0 ms [1.5] |
| Producer ahead of a stalled reader | 0.8 MB [4.3] | 0.8 MB [2.7] | 1.4 MB [2.7] | 1.4 MB [2.7] |
| 413 for a declared 100 MiB body, 64 KiB sent | 0.1 ms [0.2] | 0.3 ms [0.4] | 0.1 ms [0.3] | **none in 10 s** [none] |
| **200 open event streams**: threads | 202 | **403** | **2** | **2** |
| Resident memory, idle → 200 streams (MB) | 1.8 → 18.6 | 1.9 → 11.2 | 2.0 → 6.6 | 2.3 → 7.9 |
| Closing all 200 noticed within | 3 ms | **399 ms** | 3 ms | 2 ms |
| Small JSON request, keep-alive / new connection (µs) | 29 / 74 [88 / 236] | 67 / 96 [186 / 244] | 28 / 65 [76 / 120] | 27 / 69 [130 / 146] |

### Upstream

| | std (httparse) | tiny_http | hyper | axum |
| :--- | :--- | :--- | :--- | :--- |
| Last release; last commit | httparse 1.10.1 (2025-03); active (2026-12) | **0.12.0 (2022-10); last commit 2023-05** | 1.13.1 (2026-12); active | 0.8.9 (2026-04); active |
| License | MIT OR Apache-2.0 | MIT OR Apache-2.0 | MIT | MIT |

## Findings

1. **The size question is settled by M0-25.**
   - **Standalone**: the async stacks cost 652 KB (hyper) and 871 KB (axum), against 291 KB for a hand-written server.
   - **If `object_store` is picked for remote I/O**: tokio and hyper are already in the binary. hyper then adds 405 KB and one crate (hyper-util), and axum 808 KB and six crates. object_store itself is 5.9 MB and 115 crates, so the server's share is small either way.
2. **Streaming and events work on every stack, but tiny_http needs a workaround.**
   - **tiny_http**: a `Response` body passes through tiny_http's buffering, which writes only when a buffer fills, so events arrive kilobytes late. With events every 50 to 500 ms, curl received nothing in the first 3 s, where the std server delivered 10 events in 2 s. The fix is `Request::into_writer` with the response head and chunk framing written by hand, which gives up tiny_http's own response handling.
   - **hyper and axum**: they write each frame as it is produced.
   - **axum**: it has a typed SSE response (`Sse`, `Event`, `KeepAlive`), so pings are one line.
   - **The others**: three lines of formatting.
3. **Only hyper and axum notice a closed client without extra work.**
   - **hyper and axum** keep reading the socket while writing a response, so a closed tab ends its stream in under 0.3 ms, even if the stream is idle.
   - **std** does the same only because its event wait reads the socket with a timeout, which had to be written. Between writes of a body it has no such wait.
   - **tiny_http** notices only when a write fails: after 1 s with events every 500 ms, and **after 30 s** with only 15-s pings. Until then the thread, the job's event subscription, and anything the stream holds stay alive. The contract sends pings every 15 s precisely to keep idle streams open.
4. **Thread per connection costs memory, not correctness, at explorer scale.**
   - **Threads**: at 200 open streams, std has 202 threads and tiny_http 403 (two per connection). hyper and axum serve all of them on their one runtime thread.
   - **Memory**: 19 MB for std against 7–8 MB for hyper and axum, measured in the process that also runs the test client.
   - **At explorer scale**: one user opens a handful of connections, so none of this matters. It matters if `db.ui()` sessions accumulate in a long-lived notebook, or if the server is later exposed beyond loopback (spec open question 3).
5. **The edge cases come for free only in the maintained stacks.**
   - **Hand-written server**: answering 413 and closing with the request body unread makes the OS reset the connection, which can destroy the response before the client reads it. The std server needs a half-close and a bounded drain to make the 413 reliable. Pipelining, slow clients, header limits, and the rest of HTTP/1.1's corners are the hand-written server's to find.
   - **axum's `DefaultBodyLimit`** rejects only after reading up to the limit. A client that declares 100 MiB and sends slowly gets no answer: nothing came back within 10 s. Checking `Content-Length` first, as the hyper server does, costs three lines.
6. **Performance doesn't separate them.**
   - **Speeds**: every stack moves 380–550 MB/s (the test client is the limit) and answers a small request in 27–67 µs on the M2.
   - **Backpressure**: all of them hold the producer to socket-buffer distance, 1–4 MB.
   - **The explorer's load is tiny by comparison**: at most 50,000 elements per stream, and a few requests per interaction.
7. **The engine is synchronous; hyper and axum need a runtime thread.**
   - **The runtime**: both run on one single-threaded tokio runtime in a dedicated thread, which costs nothing in the measurements above. Engine work must not run on that thread. Jobs already run on the morsel scheduler (M0-22), and streams pull from it.
   - **The bridge from the engine to a response**: a body that polls a bounded channel, the same pull model as here.

## Recommendation for M0-41

| Decision | Recommendation | Evidence |
| :--- | :--- | :--- |
| HTTP stack | **hyper 1 with hyper-util**, on a single-threaded tokio runtime in a dedicated thread, with a small hand-written router over the contract's roughly 25 endpoints | It is the maintained HTTP implementation, with immediate disconnect detection, two threads for any number of streams, and correct HTTP/1.1 edge cases (findings 3–5). With object_store (M0-25) it adds 405 KB and one crate (finding 1). Standalone it costs 361 KB more than a hand-written server, which buys the edge cases the hand-written one got wrong (finding 5) |
| If M0-25 rejects object_store | **Still hyper**: +652 KB and 15 crates, against +291 KB and one crate for a hand-written server that the project would own, edge cases included | Findings 1, 5 |
| Not chosen | **axum**: workable, but it adds 400 KB and five more crates over hyper for routing and extractors the server barely uses. Its body limit needs the same manual check, and it saves little code (175 lines against 203). **tiny_http**: unmaintained since 2023; events need a bypass; disconnects are noticed only on the next write, 30 s late on an idle stream; two threads per connection. **Hand-written**: smallest, but it fails edge cases until they are found one by one | Findings 1–5 |

## Use

```console
$ cargo test --release                        # conformance, every server
$ cargo run --release -- serve --server hyper # prints the launch URL with its token
$ curl -sN -H "Authorization: Bearer $TOKEN" "$URL/api/v1/jobs/j_1/events?count=5&interval_ms=500"
$ cargo build --release && target/release/http-spike bench --server axum > results/one.json
$ ./measure-build > results/build-$(hostname -s).jsonl    # about 8 minutes
```
