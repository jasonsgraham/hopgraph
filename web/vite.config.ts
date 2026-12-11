import { defineConfig } from "vite";

// The bundle is embedded in the hopgraph binary and served by the in-process server
// (architecture §7.1), so asset URLs are relative and nothing is loaded from a CDN.
export default defineConfig({
  base: "./",
  build: {
    outDir: "dist",
    emptyOutDir: true,
    target: "es2022",
  },
});
