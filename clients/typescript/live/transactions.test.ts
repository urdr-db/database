// Transactions (protocol 1.2) against a live `urdr` server: update
// queries, a transaction that commits, one that rolls back, and a write
// conflict between two connections.
import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { connect, PROTOCOL_VERSION, UrdrError, type Client } from "../src/index.js";
import { PASSWORD, cleanup, init, serve, type LiveServer } from "./server.js";

let server: LiveServer;
let db: Client;
let other: Client;

before(async () => {
  server = await serve(init());
  const options = { port: server.port, ca: server.ca, username: "admin", password: PASSWORD };
  db = await connect(options);
  other = await connect(options);
  await db.createDatabase("dict");
  await db.createCollection("dict", "c");
  await db.storeDocument("dict", "c/a.xml", "<a/>");
});

after(async () => {
  db?.close();
  other?.close();
  await server?.stop();
  if (server) cleanup(server.dataDir);
});

test("the server speaks protocol 1.2 and accepts update queries", async () => {
  assert.equal(db.welcome?.version?.minor, PROTOCOL_VERSION.minor);
  assert.ok(db.welcome?.languages.includes("XQUF30"));
  const r = await db.query("insert node <b/> into doc('dict/c/a.xml')/a");
  assert.equal(r.documentsChanged, 1);
  assert.equal(await db.retrieveDocumentText("dict", "c/a.xml"), "<a><b/></a>");
  assert.equal((await db.query("1")).documentsChanged, 0);
});

test("a streamed update query returns how many documents it changed", async () => {
  assert.ok(db.supportsUpdates);
  await db.createCollection("dict", "s");
  await db.storeDocument("dict", "s/s.xml", "<s/>");
  const r = await db.stream("insert node <t/> into doc('dict/s/s.xml')/s").next();
  assert.ok(r.done);
  assert.equal(r.value.documentsChanged, 1);
  // A query that changes nothing returns its items, then a zero count.
  const items: string[] = [];
  const read = db.stream("1, 2");
  for (let n = await read.next(); ; n = await read.next()) {
    if (n.done) {
      assert.equal(n.value.documentsChanged, 0);
      assert.equal(n.value.itemCount, 2);
      break;
    }
    items.push(n.value.text());
  }
  assert.deepEqual(items, ["1", "2"]);
});

test("a transaction streams a step and counts its changes", async () => {
  await db.storeDocument("dict", "s/ts.xml", "<s/>");
  const tx = await db.begin("dict");
  const run = tx.stream("insert node <t/> into doc('dict/s/ts.xml')/s");
  let r = await run.next();
  assert.ok(r.done);
  assert.equal(r.value.documentsChanged, 1);
  // The step is in the transaction only until it commits.
  assert.equal(await db.retrieveDocumentText("dict", "s/ts.xml"), "<s/>");
  r = await tx.stream("count(doc('dict/s/ts.xml')//t)").next();
  assert.ok(!r.done && r.value.text() === "1");
  await tx.commit();
  assert.equal(await db.retrieveDocumentText("dict", "s/ts.xml"), "<s><t/></s>");
});

test("a transaction's steps are saved together at the commit", async () => {
  const tx = await db.begin("dict");
  assert.equal(tx.database, "dict");
  await tx.storeDocument("c/new.xml", "<n/>", { mode: "create" });
  const r = await tx.query("delete node doc('dict/c/a.xml')/a/b");
  assert.equal(r.documentsChanged, 1);
  assert.equal(await tx.retrieveDocumentText("c/a.xml"), "<a/>");
  assert.deepEqual(await tx.queryJson("count(collection('dict/c'))"), [2]);
  // Nobody else sees the steps yet.
  await assert.rejects(other.retrieveDocument("dict", "c/new.xml"), (e: unknown) => e instanceof UrdrError && e.code === "urdr:RES0001");
  await tx.commit();
  assert.equal(await other.retrieveDocumentText("dict", "c/new.xml"), "<n/>");
  assert.equal(await other.retrieveDocumentText("dict", "c/a.xml"), "<a/>");
  await assert.rejects(tx.commit(), (e: unknown) => e instanceof UrdrError && e.code === "urdr:TXN0003");
});

test("rollback throws the steps away and can be repeated", async () => {
  const tx = await db.begin("dict");
  await tx.deleteDocument("c/new.xml");
  await tx.rollback();
  await tx.rollback();
  assert.equal(await db.retrieveDocumentText("dict", "c/new.xml"), "<n/>");
});

test("steps sent without waiting run in order", async () => {
  const tx = await db.begin("dict");
  const steps = [
    tx.storeDocument("c/order.xml", "<o/>"),
    tx.query("insert node <x/> into doc('dict/c/order.xml')/o"),
    tx.commit(),
  ];
  await Promise.all(steps);
  assert.equal(await db.retrieveDocumentText("dict", "c/order.xml"), "<o><x/></o>");
});

test("the second writer of a document gets a write conflict", async () => {
  const first = await db.begin("dict");
  const second = await other.begin("dict");
  await first.storeDocument("c/a.xml", "<one/>");
  await assert.rejects(second.storeDocument("c/a.xml", "<two/>"), (e: unknown) => e instanceof UrdrError && e.isWriteConflict);
  // The conflict rolled the second transaction back.
  await assert.rejects(second.commit(), (e: unknown) => e instanceof UrdrError && e.code === "urdr:TXN0003");
  await db.transaction(first.id, "dict").commit();
  assert.equal(await other.retrieveDocumentText("dict", "c/a.xml"), "<one/>");
});

test("a transaction stays on its database", async () => {
  await assert.rejects(db.begin("nope"), (e: unknown) => e instanceof UrdrError && e.code === "urdr:RES0001");
  await db.createDatabase("elsewhere");
  const tx = await db.begin("dict");
  const elsewhere = db.transaction(tx.id, "elsewhere");
  await assert.rejects(elsewhere.storeDocument("x.xml", "<x/>"), (e: unknown) => e instanceof UrdrError && e.code === "urdr:TXN0002");
  await tx.rollback();
});
