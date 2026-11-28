// Export and import back (decision `xml-export`) against a live `urdr`
// server: a transaction lists one moment, and an export's folder imports
// back the same names, kinds and bytes.
import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { connect, exportPath, importPath, type Client } from "../src/index.js";
import { PASSWORD, binary, cleanup, init, serve, type LiveServer } from "./server.js";

let server: LiveServer;
let db: Client;
let other: Client;
const folders: string[] = [];

before(async () => {
  server = await serve(init());
  const options = { port: server.port, ca: server.ca, username: "admin", password: PASSWORD };
  db = await connect(options);
  other = await connect(options);
  await db.createDatabase("ed");
  for (const c of ["letters", "letters/1750", "empty", "a:b"]) await db.createCollection("ed", c);
  await db.storeDocument("ed", "letters/1.xml", "<p>caf&#xE9; <![CDATA[<raw>]]></p>");
  await db.storeDocument("ed", "letters/1750/Dopis 12.xml", "<letter>vše</letter>");
  await db.storeDocument("ed", "letters/entry1", "<entry/>");
  await db.storeDocument("ed", "letters/con.xml", "<device/>");
  await db.storeDocument("ed", "a:b/urdr-export.json", "<not-a-manifest/>");
  await db.storeBinary("ed", "letters/scan", new Uint8Array([0x89, 0x50, 0, 1]));
  await db.createFullTextIndex("ed", "letters", "words", { units: ["//p", "//letter"], skip: ["note"], language: "cs" });
  await db.createRangeIndex("ed", "letters/1750", "text", {
    target: "//letter",
    fields: [{ expr: ".", type: "string", collation: "http://www.w3.org/2013/collation/UCA?lang=cs" }],
  });
  await db.setValueIndex("ed", "empty", false);
});

/** The index settings of a database, without what a build in progress shows. */
async function indexSettings(database: string) {
  return (await db.listIndexes(database, "")).map((c) => ({ ...c, valueIndexDeferred: false }));
}

after(async () => {
  db?.close();
  other?.close();
  await server?.stop();
  if (server) cleanup(server.dataDir);
  for (const f of folders) rmSync(f, { recursive: true, force: true });
});

const tempFolder = () => {
  const f = mkdtempSync(join(tmpdir(), "urdr-export-"));
  folders.push(f);
  return f;
};

/** Every collection and resource of a database: path, kind and bytes. */
async function everything(database: string): Promise<string[]> {
  const out: string[] = [];
  const pending = [""];
  while (pending.length > 0) {
    const c = pending.pop()!;
    const listing = await db.listCollection(database, c);
    for (const r of listing.resources) {
      const got = await db.retrieve(database, `${c}/${r.name}`);
      out.push(`${c}/${r.name} ${got.kind} ${Buffer.from(got.data).toString("hex")}`);
    }
    for (const sub of listing.collections) {
      out.push(sub);
      pending.push(sub);
    }
  }
  return out.sort();
}

test("a transaction lists what it sees", async () => {
  const tx = await db.begin("ed");
  await other.storeDocument("ed", "letters/later.xml", "<later/>");
  await tx.storeDocument("letters/mine.xml", "<mine/>");
  const names = (await tx.listCollection("letters")).resources.map((r) => r.name);
  assert.ok(names.includes("mine.xml") && !names.includes("later.xml"), names.join(","));
  assert.deepEqual((await tx.listCollection("")).collections, ["a:b", "empty", "letters"]);
  await tx.rollback();
  await db.deleteDocument("ed", "letters/later.xml");
});

test("an export imports back the same database", async () => {
  const folder = join(tempFolder(), "ed");
  const report = await exportPath(db, "ed", "", folder);
  assert.ok(report.oneMoment);
  assert.deepEqual([report.documents, report.binaries, report.collections], [5, 1, 4]);
  assert.equal(readFileSync(join(folder, "letters/1750/Dopis 12.xml"), "utf8"), "<letter>vše</letter>");
  assert.ok(existsSync(join(folder, "letters/%63on.xml")));
  assert.ok(existsSync(join(folder, "a%3Ab/urdr-export.json")));
  assert.ok(existsSync(join(folder, "empty")));
  assert.ok(!existsSync(join(folder, "urdr-export.json.part")));
  assert.deepEqual(
    report.renamed.map((r) => r.path).sort(),
    ["a:b", "letters/con.xml"],
  );
  await db.createDatabase("copy");
  const back = await importPath(db, folder, "copy", "/");
  assert.deepEqual(back.failed, []);
  assert.equal(back.stored, 6);
  assert.deepEqual(await everything("copy"), await everything("ed"));
  assert.equal(report.indexes, 2);
  assert.equal(back.indexes, 2);
  assert.deepEqual(await indexSettings("copy"), await indexSettings("ed"));
  // Imported again, the indexes it has, declared the same, are kept.
  const again = await importPath(db, folder, "copy", "/");
  assert.deepEqual([again.failed, again.indexes], [[], 0]);
  // And `urdr import` reads the same manifest.
  await db.createDatabase("to-rust");
  execFileSync(
    binary(),
    ["import", "--host", `localhost:${server.port}`, "--ca", join(server.dataDir, "tls", "server.crt"), folder, "to-rust", "/"],
    { env: { ...process.env, URDR_PASSWORD: PASSWORD }, stdio: "pipe" },
  );
  assert.deepEqual(await everything("to-rust"), await everything("ed"));
  assert.deepEqual(await indexSettings("to-rust"), await indexSettings("ed"));
});

test("an export needs a new or empty folder", async () => {
  const folder = tempFolder();
  writeFileSync(join(folder, "mine.txt"), "keep me");
  await assert.rejects(exportPath(db, "ed", "", folder), /not empty/);
  assert.equal(readFileSync(join(folder, "mine.txt"), "utf8"), "keep me");
});

test("the manifest lists each stored name with its file, kind and size", async () => {
  const folder = join(tempFolder(), "one");
  await exportPath(db, "ed", "letters/1750", folder);
  const manifest = JSON.parse(readFileSync(join(folder, "urdr-export.json"), "utf8"));
  assert.equal(manifest.format, "urdr-export");
  assert.equal(manifest.version, 1);
  assert.equal(manifest.collection, "letters/1750");
  assert.deepEqual(manifest.resources, [
    { path: "Dopis 12.xml", file: "Dopis 12.xml", kind: "xml", size: 21 },
  ]);
  assert.match(manifest.taken, /^\d{4}-\d\d-\d\dT\d\d:\d\d:\d\dZ$/);
});

test("an export by `urdr export` imports back through this client", async () => {
  const folder = join(tempFolder(), "from-rust");
  execFileSync(
    binary(),
    ["export", "--host", `localhost:${server.port}`, "--ca", join(server.dataDir, "tls", "server.crt"), "ed", folder],
    { env: { ...process.env, URDR_PASSWORD: PASSWORD }, stdio: "pipe" },
  );
  await db.createDatabase("from-rust");
  const back = await importPath(db, folder, "from-rust", "/");
  assert.deepEqual(back.failed, []);
  assert.deepEqual(await everything("from-rust"), await everything("ed"));
  assert.equal(back.indexes, 2);
  assert.deepEqual(await indexSettings("from-rust"), await indexSettings("ed"));
});
