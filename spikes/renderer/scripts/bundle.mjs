// Bundle size and licenses per renderer, from the last `npm run build`. A page's size is the
// gzip size of every chunk it loads, its dynamic imports included, net of the baseline page
// (the harness alone). Licenses come from the package.json of every package with a module in
// those chunks.
//
//   node scripts/bundle.mjs > results/bundle.json
import { readFileSync } from "node:fs";
import { gzipSync } from "node:zlib";

const dist = new URL("../dist/", import.meta.url).pathname;
const root = new URL("../", import.meta.url).pathname;
const manifest = JSON.parse(readFileSync(`${dist}.vite/manifest.json`, "utf8"));
const modules = JSON.parse(readFileSync(`${dist}modules.json`, "utf8"));
const BUDGET = 2 * 1024 * 1024;

/** Every chunk file `key` loads, statically or dynamically. */
function closure(key, seen = new Set()) {
  const e = manifest[key];
  if (!e || seen.has(e.file)) return seen;
  seen.add(e.file);
  for (const k of [...(e.imports ?? []), ...(e.dynamicImports ?? [])]) closure(k, seen);
  return seen;
}

const gz = (file) => gzipSync(readFileSync(dist + file), { level: 9 }).length;
const raw = (file) => readFileSync(dist + file).length;

/** The package a module path belongs to, e.g. `@luma.gl/core` or `sigma`. */
function pkg(id) {
  const m = id.match(/node_modules\/((?:@[^/]+\/)?[^/]+)/g);
  return m ? m[m.length - 1].replace("node_modules/", "") : null;
}

function license(name) {
  const p = JSON.parse(readFileSync(`${root}node_modules/${name}/package.json`, "utf8"));
  return { version: p.version, license: typeof p.license === "string" ? p.license : JSON.stringify(p.license ?? p.licenses) };
}

const pages = {};
for (const page of ["baseline", "sigma", "cosmos"]) {
  const files = [...closure(`${page}.html`)];
  const packages = {};
  for (const f of files) {
    for (const id of modules[f] ?? []) {
      const name = pkg(id);
      if (name) packages[name] = license(name);
    }
  }
  pages[page] = {
    files,
    gzip_bytes: files.reduce((s, f) => s + gz(f), 0),
    raw_bytes: files.reduce((s, f) => s + raw(f), 0),
    packages,
  };
}
for (const page of ["sigma", "cosmos"]) {
  pages[page].net_gzip_bytes = pages[page].gzip_bytes - pages.baseline.gzip_bytes;
  pages[page].net_raw_bytes = pages[page].raw_bytes - pages.baseline.raw_bytes;
  pages[page].share_of_budget = pages[page].net_gzip_bytes / BUDGET;
}
console.log(JSON.stringify(pages, null, 2));
