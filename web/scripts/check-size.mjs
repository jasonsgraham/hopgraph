// Fails if the built explorer exceeds its asset budget: 2 MB compressed (architecture §7.3).
import { readdirSync, readFileSync, statSync } from "node:fs";
import { join, relative } from "node:path";
import { gzipSync } from "node:zlib";

const BUDGET_BYTES = 2 * 1024 * 1024;
const distDir = new URL("../dist/", import.meta.url).pathname;

function files(dir) {
  return readdirSync(dir).flatMap((name) => {
    const path = join(dir, name);
    return statSync(path).isDirectory() ? files(path) : [path];
  });
}

let all;
try {
  all = files(distDir);
} catch {
  console.error(`No build output in ${distDir}; run \`npm run build\` first.`);
  process.exit(1);
}

let total = 0;
for (const path of all.sort()) {
  const gz = gzipSync(readFileSync(path), { level: 9 }).length;
  total += gz;
  console.log(`${String(gz).padStart(10)}  ${relative(distDir, path)}`);
}
const pct = ((100 * total) / BUDGET_BYTES).toFixed(1);
console.log(`${String(total).padStart(10)}  total gzip bytes (${pct}% of the 2 MB budget)`);
if (total > BUDGET_BYTES) {
  console.error("Explorer assets exceed the 2 MB compressed budget (architecture §7.3).");
  process.exit(1);
}
