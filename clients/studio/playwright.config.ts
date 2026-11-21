import { defineConfig } from "@playwright/test";
import { PREVIEW_PORT as PORT } from "./e2e/server";

// End-to-end tests: the built app in a headless browser against a live
// server (work package ST-03). Run `npm run build` first.
export default defineConfig({
  testDir: "e2e",
  globalSetup: "./e2e/global-setup.ts",
  fullyParallel: false,
  workers: 1,
  timeout: 30_000,
  reporter: process.env.CI ? "list" : "line",
  use: {
    baseURL: `http://localhost:${PORT}/`,
    // The test server's certificate is self-signed.
    ignoreHTTPSErrors: true,
    trace: "off",
  },
  webServer: {
    command: `npx vite preview --port ${PORT} --strictPort`,
    url: `http://localhost:${PORT}/`,
    reuseExistingServer: false,
  },
});
