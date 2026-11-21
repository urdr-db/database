import { rmSync } from "node:fs";
import { startServer } from "./server";

// One server for the whole run; tests find its port in URDR_PORT and its
// data directory, with the certificate, in URDR_DATA_DIR.
export default async function setup() {
  const server = await startServer();
  process.env.URDR_PORT = String(server.port);
  process.env.URDR_DATA_DIR = server.dataDir;
  return () => {
    server.stop();
    rmSync(server.dataDir, { recursive: true, force: true });
  };
}
