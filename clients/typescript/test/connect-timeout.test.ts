// The connect time limit (`connectTimeoutMs`): against a server that
// accepts the connection and never answers, `connect` and
// `connectWebSocket` give up with ConnectTimeoutError and drop the
// connection, instead of waiting forever.
import { test } from "node:test";
import assert from "node:assert/strict";
import { createServer, type AddressInfo, type Server, type Socket } from "node:net";
import { connect } from "../src/node.js";
import { connectWebSocket } from "../src/websocket.js";
import { ConnectTimeoutError, DEFAULT_CONNECT_TIMEOUT_MS } from "../src/index.js";

/** A server that accepts and says nothing; `closed` counts the
 * connections the client dropped. */
async function silent(): Promise<{ server: Server; port: number; closed: () => number }> {
  let closed = 0;
  const sockets: Socket[] = [];
  const server = createServer((s) => {
    sockets.push(s);
    // Read and drop what arrives, so the end of the connection is seen.
    s.resume();
    s.on("error", () => {});
    s.on("close", () => closed++);
  });
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const { port } = server.address() as AddressInfo;
  const close = server.close.bind(server);
  server.close = ((cb?: (err?: Error) => void) => {
    for (const s of sockets) s.destroy();
    return close(cb);
  }) as typeof server.close;
  return { server, port, closed: () => closed };
}

test("the default limit is 30 seconds, as in the Rust client", () => {
  assert.equal(DEFAULT_CONNECT_TIMEOUT_MS, 30_000);
});

test("connect gives up on a server that never answers", async () => {
  const { server, port, closed } = await silent();
  try {
    const started = Date.now();
    await assert.rejects(
      connect({ host: "127.0.0.1", port, username: "admin", password: "irrelevant", connectTimeoutMs: 300 }),
      (e: unknown) => e instanceof ConnectTimeoutError && e.message === `no answer from 127.0.0.1:${port} within 300 ms` && e.limitMs === 300,
    );
    const took = Date.now() - started;
    assert.ok(took >= 290 && took < 5000, `took ${took} ms`);
    // The client dropped its connection.
    for (let i = 0; i < 50 && closed() === 0; i++) await new Promise((r) => setTimeout(r, 20));
    assert.equal(closed(), 1);
  } finally {
    server.close();
  }
});

test("connectWebSocket gives up on a server that never answers", async () => {
  const { server, port } = await silent();
  try {
    await assert.rejects(
      connectWebSocket({ url: `ws://127.0.0.1:${port}`, username: "admin", password: "irrelevant", connectTimeoutMs: 300 }),
      (e: unknown) => e instanceof ConnectTimeoutError && e.message.endsWith("within 300 ms"),
    );
  } finally {
    server.close();
  }
});

test("whole seconds are shown in seconds", () => {
  assert.equal(new ConnectTimeoutError("db.example.org:7878", 30_000).message, "no answer from db.example.org:7878 within 30 s");
});
