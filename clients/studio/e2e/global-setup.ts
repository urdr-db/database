import { rmSync } from "node:fs";
import type { FullConfig } from "@playwright/test";
import { startServer } from "./server";

// One server for each worker, so test files that run side by side never
// see each other's databases, users or logs. Worker N (its parallel index,
// from 0) finds its server's port in URDR_PORT_N and its data directory,
// with the certificate, in URDR_DATA_DIR_N; playwright.config.ts copies
// them to URDR_PORT and URDR_DATA_DIR in that worker, which the tests read.
export default async function setup(config: FullConfig) {
  const servers = await Promise.all(Array.from({ length: config.workers }, () => startServer()));
  servers.forEach((server, i) => {
    process.env[`URDR_PORT_${i}`] = String(server.port);
    process.env[`URDR_DATA_DIR_${i}`] = server.dataDir;
  });
  // The runner itself (outside any worker) uses the first one.
  const [first] = servers;
  if (!first) throw new Error("Playwright asked for no workers");
  process.env.URDR_PORT = String(first.port);
  process.env.URDR_DATA_DIR = first.dataDir;
  return () => {
    for (const server of servers) {
      server.stop();
      rmSync(server.dataDir, { recursive: true, force: true });
    }
  };
}
