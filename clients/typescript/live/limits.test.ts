// The memory all queries share (decision `query-memory-budget`): a query
// that needs more while it is used up fails with `urdr:LIMT0005`, which
// says the server is busy, and the connection stays usable.
import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { connect, UrdrError, type Client } from "../src/index.js";
import { PASSWORD, cleanup, init, serve, type LiveServer } from "./server.js";

let server: LiveServer;
let db: Client;

before(async () => {
  server = await serve(init(), ["--max-query-memory-total", "256KiB"]);
  db = await connect({ port: server.port, ca: server.ca, username: "admin", password: PASSWORD });
});

after(async () => {
  db?.close();
  await server?.stop();
  if (server) cleanup(server.dataDir);
});

test("a query over the server's memory budget says the server is busy", async () => {
  await assert.rejects(
    db.query("count(reverse(for $i in 1 to 200000 return string($i)))"),
    (e: unknown) => e instanceof UrdrError && e.code === "urdr:LIMT0005" && e.isServerBusy && !e.fatal,
  );
  assert.deepEqual(await db.queryJson("count(1 to 10)"), [10]);
});
