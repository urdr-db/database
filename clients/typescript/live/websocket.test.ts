// The client over WebSocket against a live `urdr` server: the browser
// transport, logging in with SCRAM-SHA-256 since there is no channel
// binding.
import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { promisify } from "node:util";
import { PASSWORD, cleanup, init, serve, type LiveServer } from "./server.js";

let server: LiveServer;

before(async () => {
  server = await serve(init());
});

after(async () => {
  await server?.stop();
  if (server) cleanup(server.dataDir);
});

test("logs in and queries over WebSocket", async () => {
  const child = fileURLToPath(new URL("./websocket-child.js", import.meta.url));
  const { stdout } = await promisify(execFile)(process.execPath, [child], {
    env: {
      ...process.env,
      NODE_EXTRA_CA_CERTS: join(server.dataDir, "tls", "server.crt"),
      URDR_WS_URL: `wss://localhost:${server.port}`,
      URDR_PASSWORD: PASSWORD,
    },
  });
  assert.deepEqual(JSON.parse(stdout), {
    user: "admin",
    // No channel binding in a browser; TOKEN from protocol 1.9.
    mechanisms: ["SCRAM-SHA-256", "TOKEN"],
    values: [1, 2, 3],
    error: "err:XPST0003",
    wrongPassword: "urdr:AUTH0001",
  });
});
