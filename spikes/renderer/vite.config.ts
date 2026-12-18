import { writeFileSync } from "node:fs";
import { defineConfig } from "vite";

// One page per renderer, plus a baseline page with the harness alone. The build also writes
// dist/modules.json: the modules in each page's chunks, which scripts/bundle.mjs maps to
// packages and licenses.
export default defineConfig({
  base: "./",
  build: {
    outDir: "dist",
    emptyOutDir: true,
    target: "es2024",
    manifest: true,
    rollupOptions: {
      input: { sigma: "sigma.html", cosmos: "cosmos.html", baseline: "baseline.html" },
    },
  },
  plugins: [
    {
      name: "module-list",
      writeBundle(options, bundle) {
        const chunks: Record<string, string[]> = {};
        for (const [file, out] of Object.entries(bundle)) {
          if (out.type === "chunk") chunks[file] = out.moduleIds;
        }
        writeFileSync(`${options.dir}/modules.json`, JSON.stringify(chunks, null, 2));
      },
    },
  ],
});
