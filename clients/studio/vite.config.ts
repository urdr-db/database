import { createHash } from "node:crypto";
import { readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join, relative } from "node:path";
import { defineConfig, type Plugin } from "vite";
import react from "@vitejs/plugin-react";

/** The installable offline app (ST-13 part 4, ST-D24), built with
 * `vite build --mode app`: a web app manifest, its icons, and a service
 * worker that keeps every file of the build. */
function offlineApp(): Plugin {
  let outDir = "";
  return {
    name: "urdr-offline-app",
    apply: (_, env) => env.mode === "app" && env.command === "build",
    configResolved(config) {
      outDir = config.build.outDir;
    },
    transformIndexHtml: (html) =>
      html.replace(
        "</head>",
        `    <link rel="manifest" href="./manifest.webmanifest" />\n    <meta name="theme-color" content="#0f5c4c" />\n  </head>`,
      ),
    generateBundle() {
      const icons = ["app-icon-192.png", "app-icon-512.png", "app-icon-maskable-512.png"];
      for (const name of icons) this.emitFile({ type: "asset", fileName: name, source: readFileSync(join("app", name)) });
      const manifest = {
        name: "Urðr Studio",
        short_name: "Urðr",
        description: "Edit XQuery, XPath, XSLT and XML projects, and run them on Urdr servers.",
        id: "./",
        start_url: "./",
        scope: "./",
        display: "standalone",
        background_color: "#0b4a3d",
        theme_color: "#0f5c4c",
        icons: [
          { src: "app-icon-192.png", sizes: "192x192", type: "image/png" },
          { src: "app-icon-512.png", sizes: "512x512", type: "image/png" },
          { src: "app-icon-maskable-512.png", sizes: "512x512", type: "image/png", purpose: "maskable" },
        ],
      };
      this.emitFile({ type: "asset", fileName: "manifest.webmanifest", source: `${JSON.stringify(manifest, null, 2)}\n` });
    },
    // Once every file is written, the service worker lists them all.
    closeBundle() {
      const files: string[] = [];
      const walk = (dir: string) => {
        for (const e of readdirSync(dir, { withFileTypes: true })) {
          const path = join(dir, e.name);
          if (e.isDirectory()) walk(path);
          else if (!e.name.endsWith(".map") && e.name !== "sw.js") files.push(relative(outDir, path).split("\\").join("/"));
        }
      };
      walk(outDir);
      files.sort();
      const template = readFileSync(join("app", "sw.js"), "utf8");
      const hash = createHash("sha256").update(template);
      for (const f of files) hash.update(f).update(readFileSync(join(outDir, f)));
      const sw = template
        .replace("__VERSION__", hash.digest("hex").slice(0, 16))
        .replace("__FILES__", JSON.stringify(files.map((f) => `./${f}`)));
      writeFileSync(join(outDir, "sw.js"), sw);
    },
  };
}

// Relative asset paths, so the built app works from any folder, such as
// /studio/ on the server (work package ST-05).
export default defineConfig(({ mode }) => ({
  base: "./",
  plugins: [react(), offlineApp()],
  // The Guides page reads the user guide from docs/guide.
  server: { fs: { allow: [".", "../typescript", "../../docs/guide"] } },
  // One bundle of about 700 kB (230 kB compressed): served locally, so
  // splitting it buys little. The offline app goes to its own folder.
  // The desktop app's build (ST-15) has its own folder too, which
  // clients/desktop packs into the app.
  build: {
    outDir: mode === "app" ? "dist-app" : mode === "desktop" ? "dist-desktop" : "dist",
    sourcemap: mode !== "desktop",
    chunkSizeWarningLimit: 1000,
  },
}));
