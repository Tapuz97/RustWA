import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";
import tailwind from "@tailwindcss/vite";
import { resolve } from "node:path";
import { readFileSync } from "node:fs";

export default defineConfig({
  plugins: [react(), tailwind(), {
    name: "inline-rustwa-favicon",
    transformIndexHtml: { order: "post", handler: () => [{ tag: "link", attrs: { rel: "icon", type: "image/svg+xml", href: `data:image/svg+xml,${encodeURIComponent(readFileSync(resolve(import.meta.dirname, "../brand/rustwa-mark.svg"), "utf8"))}` }, injectTo: "head" }] },
  }],
  base: "./",
  resolve: { alias: { "@": resolve(import.meta.dirname, "src") } },
  build: {
    outDir: "../web", emptyOutDir: true, assetsInlineLimit: 1024 * 1024, cssCodeSplit: false,
    rolldownOptions: { output: { entryFileNames: "app.js", codeSplitting: false, assetFileNames: (asset) => asset.name?.endsWith(".css") ? "app.css" : "[name][extname]" } },
  },
});
