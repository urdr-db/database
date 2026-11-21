import { rmSync } from "node:fs";
import { startServer } from "./server";

// One server for the whole run; tests find its port in URDR_PORT.
export default async function setup() {
  const server = await startServer();
  process.env.URDR_PORT = String(server.port);
  return () => {
    server.stop();
    rmSync(server.dataDir, { recursive: true, force: true });
  };
}
