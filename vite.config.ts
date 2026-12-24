import { defineConfig } from "vite";

export default defineConfig({
  clearScreen: false,
  server: { port: 1437, strictPort: true, watch: { ignored: ["**/target/**", "**/src-tauri/**"] } },
  build: { target: "chrome120", chunkSizeWarningLimit: 1500 },
});
