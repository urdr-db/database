// Index administration (decision `index-admin`) against a live `urdr`
// server: range indexes declared, listed, used and dropped, and a
// collection's value index switched off and on.
import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { connect, UrdrError, type Client, type RangeIndex } from "../src/index.js";
import { PASSWORD, cleanup, init, serve, type LiveServer } from "./server.js";

let server: LiveServer;
let db: Client;

before(async () => {
  server = await serve(init());
  db = await connect({ port: server.port, ca: server.ca, username: "admin", password: PASSWORD });
  await db.createDatabase("d");
  await db.createCollection("d", "c");
  await db.storeDocument(
    "d",
    "c/1.xml",
    '<r><e n="2" w="b"/><e n="10" w="č"/></r>',
    { mode: "create" },
  );
});

after(async () => {
  db?.close();
  await server?.stop();
  if (server) cleanup(server.dataDir);
});

const isCode = (code: string) => (e: unknown) => e instanceof UrdrError && e.code === code;

test("a range index is declared, listed, used and dropped", async () => {
  const index: RangeIndex = {
    target: "//e",
    fields: [
      { expr: "@n", type: "integer" },
      { expr: "@w", type: "string", collation: "http://www.w3.org/2013/collation/UCA?lang=cs" },
    ],
  };
  await db.createRangeIndex("d", "c", "num", index);
  await db.createRangeIndex("d", "c", "word", { target: "//e", fields: [{ expr: "@w", type: "string" }] });
  await assert.rejects(db.createRangeIndex("d", "c", "num", index), isCode("urdr:RES0002"));
  await assert.rejects(
    db.createRangeIndex("d", "c", "bad", { target: "//e[1]", fields: index.fields }),
    isCode("urdr:INDX0001"),
  );
  await assert.rejects(
    db.createRangeIndex("d", "c", "bad", { target: "//e", fields: [] }),
    isCode("urdr:INDX0001"),
  );

  const [c] = await db.listIndexes("d", "c");
  assert.deepEqual(c.range, [
    { name: "num", ...index },
    { name: "word", target: "//e", fields: [{ expr: "@w", type: "string" }] },
  ]);

  const plan = await db.explain("//e[@w = 'b']", { context: { database: "d", path: "c/1.xml" } });
  assert.match(plan, /RangeScan/);

  await db.dropRangeIndex("d", "c", "num");
  await db.dropRangeIndex("d", "c", "word");
  assert.deepEqual((await db.listIndexes("d", "c"))[0].range, []);
  await assert.rejects(db.dropRangeIndex("d", "c", "num"), isCode("urdr:RES0001"));
});

test("the value index can be switched off and on", async () => {
  await db.setValueIndex("d", "c", false);
  let [c] = await db.listIndexes("d", "c");
  assert.equal(c.valueIndex, false);
  assert.deepEqual(await db.queryJson("count(collection('d/c')//e[@w = 'b'])"), [1]);
  await db.setValueIndex("d", "c", true);
  [c] = await db.listIndexes("d", "c");
  assert.equal(c.valueIndex, true);
  assert.equal(c.valueIndexDeferred, false);
  await assert.rejects(db.setValueIndex("d", "nope", true), isCode("urdr:RES0001"));
});

test("a database's indexes are checked against its documents", async () => {
  const sound = await db.checkIndexes("d");
  assert.equal(sound.documents, 1);
  assert.ok(sound.entries > 0);
  assert.equal(sound.problemCount, 0);
  assert.deepEqual([sound.problems, sound.waiting, sound.waitingCount], [[], [], 0]);
  await assert.rejects(db.checkIndexes("nope"), isCode("urdr:RES0001"));
  // The connection goes on after a check that was given up.
  await db.checkIndexes("d", { signal: AbortSignal.abort() }).catch((e: unknown) => {
    assert.ok(isCode("urdr:CANC0001")(e), String(e));
  });
  assert.equal((await db.checkIndexes("d")).problemCount, 0);
});
