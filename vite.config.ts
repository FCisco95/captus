import { defineConfig } from "vite";
import { resolve } from "node:path";

// One HTML page per window. Each page belongs to one area of src/ (see docs/ARCHITECTURE.md).
const pages = ["overlay", "editor", "pill", "settings", "recorder", "note"];

export default defineConfig({
  clearScreen: false,
  server: { port: 1430, strictPort: true },
  build: {
    target: "es2022",
    rollupOptions: {
      input: Object.fromEntries(pages.map((p) => [p, resolve(__dirname, `${p}.html`)])),
    },
  },
});
