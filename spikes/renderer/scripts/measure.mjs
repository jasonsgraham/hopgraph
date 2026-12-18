// Runs every renderer on every fixture in a fresh page of a GPU-backed Chrome, and prints one
// JSON line per run. The first run of each pair also saves a screenshot of the final layout.
//
//   node scripts/measure.mjs --chrome PATH --out results/ref-mac [--reps 2]
//        [--renderers sigma,cosmos] [--fixtures 5k,50k,200k] [--vsync] [--headed] [--flag F]...
//
// Without --vsync, Chrome runs with vsync and its frame-rate limit off, so the frame rate shows
// what the renderer can sustain rather than the display's refresh rate. Needs `npm run build`
// and the fixtures (scripts/fixtures.mjs) first.
import { createReadStream, existsSync, mkdirSync, statSync, writeFileSync } from "node:fs";
import { createServer } from "node:http";
import { extname, join, normalize } from "node:path";
import { parseArgs } from "node:util";
import puppeteer from "puppeteer-core";

const { values: a } = parseArgs({
  options: {
    chrome: { type: "string" },
    out: { type: "string" },
    reps: { type: "string", default: "2" },
    renderers: { type: "string", default: "sigma,cosmos" },
    fixtures: { type: "string", default: "5k,50k,200k" },
    vsync: { type: "boolean", default: false },
    headed: { type: "boolean", default: false },
    flag: { type: "string", multiple: true, default: [] },
    width: { type: "string", default: "1440" },
    height: { type: "string", default: "900" },
    scale: { type: "string", default: "2" },
  },
});
if (!a.chrome || !a.out) {
  console.error("usage: node scripts/measure.mjs --chrome PATH --out DIR [options]; see the header");
  process.exit(2);
}

const dist = new URL("../dist/", import.meta.url).pathname;
if (!existsSync(join(dist, "fixtures/index.json"))) {
  console.error("dist/ has no fixtures: run scripts/fixtures.mjs, then npm run build");
  process.exit(1);
}
const types = { ".html": "text/html", ".js": "text/javascript", ".json": "application/json" };
const server = createServer((req, res) => {
  const path = join(dist, normalize(decodeURIComponent(new URL(req.url, "http://x").pathname)));
  if (!path.startsWith(dist) || !existsSync(path) || statSync(path).isDirectory()) {
    res.writeHead(404).end();
    return;
  }
  res.writeHead(200, { "content-type": types[extname(path)] ?? "application/octet-stream" });
  createReadStream(path).pipe(res);
});
await new Promise((r) => server.listen(0, "127.0.0.1", r));
const base = `http://127.0.0.1:${server.address().port}`;

const args = ["--ignore-gpu-blocklist", "--enable-gpu", ...a.flag];
if (!a.vsync) args.push("--disable-gpu-vsync", "--disable-frame-rate-limit");
const browser = await puppeteer.launch({
  executablePath: a.chrome,
  headless: !a.headed,
  args,
  defaultViewport: { width: +a.width, height: +a.height, deviceScaleFactor: +a.scale },
  protocolTimeout: 600_000,
});
mkdirSync(a.out, { recursive: true });
const lines = [];
try {
  for (const fixture of a.fixtures.split(",")) {
    for (let rep = 0; rep < +a.reps; rep++) {
      for (const renderer of a.renderers.split(",")) {
        const page = await browser.newPage();
        const errors = [];
        page.on("pageerror", (e) => errors.push(String(e)));
        page.on("console", (m) => m.type() === "error" && errors.push(m.text()));
        await page.goto(`${base}/${renderer}.html?f=${fixture}`);
        const result = await page.evaluate(() => window.__result);
        if (rep === 0) await page.screenshot({ path: join(a.out, `${renderer}-${fixture}.png`) });
        const line = JSON.stringify({ rep, vsync: a.vsync, flags: args, errors, ...result });
        console.log(line);
        lines.push(line);
        await page.close();
      }
    }
  }
} finally {
  await browser.close();
  server.close();
  writeFileSync(join(a.out, "runs.jsonl"), lines.join("\n") + "\n");
}
