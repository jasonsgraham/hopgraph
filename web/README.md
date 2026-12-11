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
