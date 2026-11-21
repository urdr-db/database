import { defineConfig } from "vite";
import react from "@vitejs/plugin-react";

// Relative asset paths, so the built app works from any folder, such as
// /studio/ on the server (work package ST-05).
export default defineConfig({
  base: "./",
  plugins: [react()],
  // The Guides page reads the user guide from docs/guide.
  server: { fs: { allow: [".", "../typescript", "../../docs/guide"] } },
  // One bundle of about 700 kB (230 kB compressed): served locally, so
  // splitting it buys little.
  build: { outDir: "dist", sourcemap: true, chunkSizeWarningLimit: 1000 },
});
