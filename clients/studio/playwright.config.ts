import { defineConfig } from "@playwright/test";
import { APP_PORT, PREVIEW_PORT as PORT } from "./e2e/server";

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
    // On CI, the Google Chrome installed on the runner: the Chrome for
    // Testing build Playwright 1.63 downloads (153.0.8010.12) crashes when a
    // page reads a folder handle back from IndexedDB, which projects kept
    // in a folder on disk do (ST-13 part 3). Later Chromes do not.
    ...(process.env.CI ? { channel: "chrome" } : {}),
    // The login screen's ink is drawn once and stays still, as for users
    // who ask for reduced motion: animated, it costs a headless browser
    // without a GPU enough to push long tests past their timeout on CI.
    // The ink's own test asks for motion.
    reducedMotion: "reduce",
    trace: "off",
  },
  webServer: [
    {
      command: `npx vite preview --port ${PORT} --strictPort`,
      url: `http://localhost:${PORT}/`,
      reuseExistingServer: false,
    },
    // The offline app build (ST-13 part 4), from dist-app.
    {
      command: `npx vite preview --mode app --port ${APP_PORT} --strictPort`,
      url: `http://localhost:${APP_PORT}/`,
      reuseExistingServer: false,
    },
  ],
});
