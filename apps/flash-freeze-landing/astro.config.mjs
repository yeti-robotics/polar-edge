// @ts-check
import { defineConfig } from "astro/config";

// Fully static: Cloudflare Pages serves dist/ as-is. No adapter, no server.
export default defineConfig({
  site: "https://flashfreeze.yetirobotics.org",
  trailingSlash: "never",
  // Compression drops the space between a line-ending word and a link on the next line.
  compressHTML: false,
  build: { format: "file" },
});
