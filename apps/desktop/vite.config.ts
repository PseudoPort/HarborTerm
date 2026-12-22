import { svelte } from "@sveltejs/vite-plugin-svelte";
import { defineConfig } from "vite";

export default defineConfig({
  plugins: [svelte()],
  // Keep Rust errors on the screen when Tauri runs this.
  clearScreen: false,
  server: {
    host: "127.0.0.1",
    // The same port as devUrl in tauri.conf.json.
    port: 1420,
    strictPort: true,
    watch: { ignored: ["**/src-tauri/**"] },
  },
});
