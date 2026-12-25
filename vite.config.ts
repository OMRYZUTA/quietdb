import { defineConfig } from "vitest/config";
import { svelte } from "@sveltejs/vite-plugin-svelte";

// In a plain browser the UI talks to the dev bridge (crates/quietdb-bridge)
// through this proxy; inside Tauri it uses IPC instead.
const bridge = process.env.QUIETDB_BRIDGE ?? "http://127.0.0.1:1421";

export default defineConfig({
  plugins: [svelte()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    proxy: { "/api": bridge },
  },
  build: {
    target: "safari15",
    chunkSizeWarningLimit: 1200,
  },
  test: {
    include: ["src/**/*.test.ts"],
  },
});
