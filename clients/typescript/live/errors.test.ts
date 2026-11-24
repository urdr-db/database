// What the client reports when the network or the server lets it down:
// nobody listening, a hang-up during the handshake, a certificate for
// another name, and a server that goes away in the middle of a session.
// Each must reject with an error the caller can show, never hang.
import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { createServer, type AddressInfo } from "node:net";
import { connect, ConnectionClosedError, type Client } from "../src/index.js";
import { PASSWORD, cleanup, init, serve, type LiveServer } from "./server.js";

let server: LiveServer;

before(async () => {
  server = await serve(init());
});

after(async () => {
  await server?.stop();
  if (server) cleanup(server.dataDir);
});

/** A port nobody listens on: bound, then released. */
async function closedPort(): Promise<number> {
  const s = createServer();
  await new Promise<void>((resolve) => s.listen(0, "127.0.0.1", resolve));
  const { port } = s.address() as AddressInfo;
  await new Promise<void>((resolve) => s.close(() => resolve()));
  return port;
}

test("nobody listening rejects with the system's error", async () => {
  const port = await closedPort();
  await assert.rejects(
    connect({ host: "127.0.0.1", servername: "localhost", port, ca: server.ca, username: "admin", password: PASSWORD }),
    (e: NodeJS.ErrnoException) => e.code === "ECONNREFUSED",
  );
});

test("a hang-up during the handshake rejects", async () => {
  const s = createServer((socket) => socket.destroy());
  await new Promise<void>((resolve) => s.listen(0, "127.0.0.1", resolve));
  const { port } = s.address() as AddressInfo;
  try {
    await assert.rejects(
      connect({ host: "127.0.0.1", servername: "localhost", port, ca: server.ca, username: "admin", password: PASSWORD }),
      (e: NodeJS.ErrnoException) => typeof e.code === "string" && e.code.length > 0,
    );
  } finally {
    s.close();
  }
});

test("a certificate for another host name is refused", async () => {
  await assert.rejects(
    connect({ host: "127.0.0.1", servername: "elsewhere.example", port: server.port, ca: server.ca, username: "admin", password: PASSWORD }),
    (e: NodeJS.ErrnoException) => e.code === "ERR_TLS_CERT_ALTNAME_INVALID",
  );
});

test("a server that goes away mid-session fails what is pending and what follows", async () => {
  // A server of its own, so the others keep theirs.
  const own = await serve(init());
  let client: Client | undefined;
  try {
    client = await connect({ port: own.port, ca: own.ca, username: "admin", password: PASSWORD });
    assert.equal((await client.query("1 + 1")).items.length, 1);

    // A query still running when the server is killed fails with the
    // connection.
    const pending = client.query("count(for $i in 1 to 2000000000 where $i mod 7 = 3 return $i)");
    pending.catch(() => {});
    await new Promise((r) => setTimeout(r, 100));
    await own.stop();
    await assert.rejects(pending, ConnectionClosedError);

    // Later requests fail at once instead of waiting for an answer.
    const started = Date.now();
    await assert.rejects(client.query("2 + 2"), ConnectionClosedError);
    assert.ok(Date.now() - started < 5000, "the request waited for an answer");
  } finally {
    client?.close();
    await own.stop();
    cleanup(own.dataDir);
  }
});
