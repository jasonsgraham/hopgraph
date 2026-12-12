# Web explorer

The TypeScript web explorer, served in-process by `hopgraph-server` and embedded in the `hopgraph` binary (architecture §7). Users never need Node; it is a build-time tool only.

**Status: skeleton (M0-04).** A placeholder page built with Vite and TypeScript. The graph renderer is chosen in M0-23 ([#19](https://github.com/jasonsgraham/hopgraph/issues/19)), the API contract and mock server come from M0-14 ([#12](https://github.com/jasonsgraham/hopgraph/issues/12)), and the explorer itself is built in M6.

## Build

Requires Node 22 or later.

```console
$ cd web
$ npm ci
$ npm run build        # type-check, then bundle into web/dist/
$ npm run check-size   # fail if the bundle exceeds 2 MB gzip (architecture §7.3)
$ npm run dev          # local dev server
```

Asset URLs are relative and nothing loads from a CDN, so the bundle works offline from the embedded server.

## Mock server

Until the engine serves the API (M6), the app builds against a mock of [specs/web-api.md](../specs/web-api.md) with a fixed fixture graph (Zachary's karate club):

```console
$ npm run mock                         # prints the launch URL with its token; PORT=<n> fixes the port
$ node mock/server.mjs --allow-writes  # also: --read-only, to exercise the write rules
$ npm run mock:test                    # smoke test of every endpoint, run in CI
```

The mock enforces the token, Host and Origin checks, jobs with progress events and cancellation, the element budget, the write rules, and the error shape, with canned data instead of an engine. It isn't part of the built app.
