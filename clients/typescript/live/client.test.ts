// The client against a live `urdr` server: TLS, SCRAM-SHA-256-PLUS login,
// documents, queries and errors.
import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { request as httpsRequest } from "node:https";
import { fileURLToPath } from "node:url";
import { connect, downloadBackup, importPath, uploadBackup, UrdrError, type Client } from "../src/index.js";
import { PASSWORD, cleanup, init, serve, type LiveServer } from "./server.js";
import { sameMarkup } from "./xml.js";

const fixture = readFileSync(
  fileURLToPath(new URL("../../../../testdata/fixtures/haller1_0001-0017.xml", import.meta.url)),
);
const context = { database: "dict", path: "haller/haller1_0001-0017.xml" };

let server: LiveServer;
let db: Client;

before(async () => {
  server = await serve(init());
  db = await connect({ port: server.port, ca: server.ca, username: "admin", password: PASSWORD });
});

after(async () => {
  db?.close();
  await server?.stop();
  if (server) cleanup(server.dataDir);
});

test("logs in with channel binding", () => {
  assert.equal(db.user, "admin");
  assert.equal(db.welcome?.authMechanisms[0], "SCRAM-SHA-256-PLUS");
  assert.equal(db.sessionId.length, 16);
});

test("a wrong password is refused", async () => {
  await assert.rejects(
    connect({ port: server.port, ca: server.ca, username: "admin", password: "nope nope" }),
    (e: unknown) => e instanceof UrdrError && e.code === "urdr:AUTH0001" && e.fatal,
  );
});

test("a login token logs in again without the password until revoked", async () => {
  const { token, expiresInSeconds } = await db.createToken();
  assert.equal(expiresInSeconds, 3600);
  const again = await connect({ port: server.port, ca: server.ca, username: "admin", password: "", token });
  assert.equal(again.user, "admin");
  assert.equal(again.welcome?.authMechanisms.at(-1), "TOKEN");
  const fresh = await again.createToken();
  await again.revokeToken(token);
  await again.revokeToken(token);
  again.close();
  await assert.rejects(
    connect({ port: server.port, ca: server.ca, username: "admin", password: "", token }),
    (e: unknown) => e instanceof UrdrError && e.code === "urdr:AUTH0001",
  );
  await db.revokeToken(fresh.token);
});

test("an untrusted certificate is refused", async () => {
  await assert.rejects(connect({ port: server.port, username: "admin", password: PASSWORD }));
});

test("stores, queries and fetches the Haller fixture", async () => {
  await db.createDatabase("dict");
  await db.createCollection("dict", "haller");
  await db.storeDocument(context.database, context.path, fixture, { mode: "create" });

  const values = await db.queryJson("//lemma[. = 'všemír']/ancestor::entry/@num", { context });
  assert.deepEqual(values, ["1"]);

  const fetched = await db.retrieveDocument(context.database, context.path);
  assert.equal(
    sameMarkup(Buffer.from(fetched).toString("utf8")),
    sameMarkup(fixture.toString("utf8")),
    "round trip (architecture invariant 21)",
  );
});

test("explains a query without running it", async () => {
  const plan = await db.explain("//lemma[. = 'všemír']/ancestor::entry/@num", { context });
  assert.match(plan, /IndexScan|AxisStep/);
  assert.ok(!plan.includes("<"), plan);
});

test("passes external variables", async () => {
  const query = "declare variable $word as xs:string external; //lemma[. = $word]/ancestor::entry/@num";
  assert.deepEqual(await db.queryJson(query, { context, variables: { word: "všemír" } }), ["1"]);
  // Input is a value, never query text.
  const attack = "'] | //entry | //lemma['";
  assert.deepEqual(await db.queryJson(query, { context, variables: { word: attack } }), []);
  const typed = await db.queryJson(
    "declare variable $n external; declare variable $d as xs:date external; declare variable $j external; ($n, $d, $j)",
    { variables: { n: [1, 2], d: { type: "xs:date", lexical: "2026-11-19" }, j: { json: '{"a": true}' } } },
  );
  assert.deepEqual(typed, [1, 2, "2026-11-19", { a: true }]);
  // A variable in a namespace is named Q{uri}local.
  const namespaced = await db.queryJson('declare namespace e = "urn:e"; declare variable $e:x external; $e:x', {
    variables: { "Q{urn:e}x": "in a namespace" },
  });
  assert.deepEqual(namespaced, ["in a namespace"]);
  await assert.rejects(db.queryJson("declare variable $n external; $n"), (e: unknown) => {
    assert.ok(e instanceof UrdrError);
    assert.equal(e.code, "err:XPDY0002");
    return true;
  });
});

test("a query may ask for fewer threads and gets the same", async () => {
  // A loop in a function, long enough for the server to hand its turns to
  // other threads (protocol 1.16).
  const rows =
    "declare function local:r($s) { for $x in $s return " +
    "<r n='{$x}'>{ sum(for $i in 1 to 40 return $i * $x) }</r> }; " +
    "let $r := local:r(1 to 3000) return (count($r), string($r[3000]), " +
    "every $i in 2 to 3000 satisfies $r[$i - 1] << $r[$i])";
  const whole = await db.queryJson(rows);
  assert.deepEqual(whole, [3000, "2460000", true]);
  for (const cores of [0, 1, 2, 1000]) {
    assert.deepEqual(await db.queryJson(rows, { cores }), whole, `${cores} threads`);
  }
});

test("an administrator sets the threads one query may use", async () => {
  // Protocol 1.17. The server keeps the number, so it is forgotten again
  // before the test ends.
  const first = await db.limits();
  assert.equal(first.queryCores, first.defaultQueryCores);
  assert.equal(first.configuredQueryCores, undefined);
  assert.equal(first.keptQueryCores, undefined);
  assert.equal(first.mostQueryCores, 64);
  try {
    const set = await db.setQueryCores(2);
    assert.deepEqual(set, { ...first, queryCores: 2, keptQueryCores: 2 });
    assert.deepEqual(await db.limits(), set);
    assert.deepEqual(await db.queryJson("sum(for $x in 1 to 2000 return $x)"), [2001000]);
    for (const wrong of [0, 65]) {
      await assert.rejects(db.setQueryCores(wrong), (e: unknown) => {
        assert.ok(e instanceof UrdrError);
        assert.equal(e.code, "urdr:RES0003");
        return true;
      });
    }
  } finally {
    assert.deepEqual(await db.forgetQueryCores(), first);
  }
});

test("a time limit stops a long query", async () => {
  // Walks the document again and again until it is stopped, however fast
  // the server walks: it starts from the context item, so the path index
  // cannot answer it.
  const slow = "let $d := . return count((1 to 1000000000000000000) ! count($d//*//*//*))";
  await assert.rejects(db.query(slow, { context, timeoutMs: 100 }), (e: unknown) => {
    assert.ok(e instanceof UrdrError);
    assert.equal(e.code, "urdr:TIME0001");
    assert.equal(e.fatal, false);
    return true;
  });
  assert.deepEqual(await db.queryJson("1"), [1]);
});

test("streams result items", async () => {
  const kinds: string[] = [];
  for await (const item of db.stream("//lemma[. = 'všemír']", { context })) {
    kinds.push(item.kind);
    assert.match(item.text(), /^<lemma[^>]*>všemír<\/lemma>$/);
  }
  assert.deepEqual(kinds, ["element"]);
});

test("errors carry codes and spans", async () => {
  await assert.rejects(db.query("//lemma[", { context }), (e: unknown) => {
    assert.ok(e instanceof UrdrError);
    assert.equal(e.code, "err:XPST0003");
    assert.equal(e.fatal, false);
    assert.ok(e.span && e.span.startLine === 1);
    return true;
  });
  await assert.rejects(
    db.retrieveDocument("dict", "haller/missing.xml"),
    (e: unknown) => e instanceof UrdrError && e.code === "urdr:RES0001",
  );
  await assert.rejects(
    db.storeDocument("dict", "haller/bad.xml", "<a>"),
    (e: unknown) => e instanceof UrdrError && e.code === "urdr:DOC0001",
  );
  // The connection survives request errors.
  assert.deepEqual(await db.queryJson("//entry[@num = '1']/@num", { context }), ["1"]);
});

test("large documents travel in pieces", async () => {
  const big = `<r>${"<x>všemír</x>".repeat(200_000)}</r>`;
  const small = await connect({
    port: server.port,
    ca: server.ca,
    username: "admin",
    password: PASSWORD,
    maxFrameSize: 64 * 1024,
  });
  try {
    await small.storeDocument("dict", "haller/big.xml", big);
    assert.equal(await small.retrieveDocumentText("dict", "haller/big.xml"), big);
  } finally {
    small.close();
  }
});

test("saves only if nobody changed the document since it was read", async () => {
  const path = "haller/edited.xml";
  const first = await db.storeDocument("dict", path, "<e>1</e>");
  const read = await db.retrieveDocumentTextVersioned("dict", path);
  assert.equal(read.version, first);

  // Someone else saves meanwhile: the stale save is refused.
  const theirs = await db.storeDocument("dict", path, "<e>theirs</e>");
  assert.notEqual(theirs, first);
  await assert.rejects(
    db.storeDocument("dict", path, "<e>mine</e>", { expectedVersion: read.version }),
    (e: unknown) => e instanceof UrdrError && e.isVersionConflict,
  );
  assert.equal(await db.retrieveDocumentText("dict", path), "<e>theirs</e>");

  // With the current version, the save goes through and gives a new one.
  const mine = await db.storeDocument("dict", path, "<e>mine</e>", { expectedVersion: theirs });
  assert.notEqual(mine, theirs);
  const listed = (await db.listCollection("dict", "haller")).resources.find((r) => r.name === "edited.xml");
  assert.equal(listed?.version, mine);

  // Deletes check too.
  await assert.rejects(
    db.deleteDocument("dict", path, { expectedVersion: theirs }),
    (e: unknown) => e instanceof UrdrError && e.code === "urdr:RES0004",
  );
  await db.deleteDocument("dict", path, { expectedVersion: mine });
});

test("stores and fetches binary resources byte for byte", async () => {
  // Bytes no XML parser would take, larger than a frame.
  const data = Uint8Array.from({ length: 300_000 }, (_, i) => i % 251);
  const first = await db.storeBinary("dict", "haller/blob.bin", data);
  const got = await db.retrieve("dict", "haller/blob.bin");
  assert.equal(got.kind, "binary");
  assert.equal(got.version, first);
  assert.ok(Buffer.from(got.data).equals(Buffer.from(data)), "the bytes came back changed");

  // A string is stored as UTF-8 and not parsed; versions are checked.
  const query = "for $l in //lemma return string($l) (: všemír :)";
  await assert.rejects(
    db.storeBinary("dict", "haller/blob.bin", query, { expectedVersion: "nope" }),
    (e: unknown) => e instanceof UrdrError && e.isVersionConflict,
  );
  await db.storeBinary("dict", "haller/lemmas.xq", query, { mode: "create" });
  assert.equal(await db.retrieveDocumentText("dict", "haller/lemmas.xq"), query);
  const listed = (await db.listCollection("dict", "haller")).resources.find((r) => r.name === "lemmas.xq");
  assert.equal(listed?.kind, "binary");

  // In a transaction too.
  const tx = await db.begin("dict");
  await tx.storeBinary("haller/tx.xq", "1 + 1");
  assert.equal((await tx.retrieve("haller/tx.xq")).kind, "binary");
  await tx.commit();
  assert.equal(await db.retrieveDocumentText("dict", "haller/tx.xq"), "1 + 1");
  assert.equal((await db.retrieve("dict", context.path)).kind, "xml");
});

test("manages users, roles and grants", async () => {
  await db.createDatabase("notes");
  await db.createUser("ada", "ada's long password");
  await db.createRole("readers");
  await db.addRole("ada", "readers");
  await db.grant({ role: "readers" }, { privilege: "read", database: "notes" });
  await db.grant({ user: "ada" }, { privilege: "create-database" });

  const users = await db.listUsers();
  assert.deepEqual(
    users.map((u) => u.name),
    ["admin", "ada"],
  );
  assert.deepEqual(users[1], {
    name: "ada",
    roles: ["readers"],
    grants: [{ privilege: "create-database" }],
  });
  assert.deepEqual(await db.listRoles(), [
    { name: "readers", grants: [{ privilege: "read", database: "notes" }] },
  ]);

  const ada = await connect({ port: server.port, ca: server.ca, username: "ada", password: "ada's long password" });
  try {
    await assert.rejects(
      ada.dropDatabase("notes"),
      (e: unknown) => e instanceof UrdrError && e.code === "urdr:PERM0001",
    );
    // Creating a database gives its creator manage on it.
    await ada.createDatabase("ada");
    await ada.createCollection("ada", "drafts");
    await ada.setPassword("ada", "ada's new password");
    await assert.rejects(ada.listUsers(), (e: unknown) => e instanceof UrdrError && e.code === "urdr:PERM0001");
    // Anyone may read their own privileges, roles' grants included.
    const mine = await ada.showPrivileges();
    assert.equal(mine.user, "ada");
    assert.deepEqual(mine.roles, ["readers"]);
    // Creating a database gave ada manage on it as a grant of her own.
    assert.deepEqual(mine.grants, [
      { privilege: "create-database" },
      { privilege: "manage", database: "ada" },
      { privilege: "read", database: "notes" },
    ]);
  } finally {
    ada.close();
  }
  await assert.rejects(
    connect({ port: server.port, ca: server.ca, username: "ada", password: "ada's long password" }),
    (e: unknown) => e instanceof UrdrError && e.code === "urdr:AUTH0001",
  );
  await db.revoke({ role: "readers" }, { privilege: "read", database: "notes" });
  await db.dropRole("readers");
  await db.dropUser("ada");
  assert.deepEqual(await db.listRoles(), []);
});

test("lists databases and collections", async () => {
  await db.createDatabase("tree");
  await db.createCollection("tree", "a");
  await db.createCollection("tree", "a/deep");
  await db.storeDocument("tree", "a/2.xml", "<e/>", { mode: "create" });
  await db.storeDocument("tree", "a/1.xml", "<e/>", { mode: "create" });

  const dbs = await db.listDatabases();
  assert.ok(dbs.includes("tree"));
  assert.deepEqual(dbs, [...dbs].sort());
  assert.deepEqual(await db.listCollection("tree"), { collections: ["a"], resources: [] });

  const a = await db.listCollection("tree", "a");
  assert.deepEqual(a.collections, ["a/deep"]);
  assert.deepEqual(
    a.resources.map((r) => [r.name, r.kind]),
    [
      ["1.xml", "xml"],
      ["2.xml", "xml"],
    ],
  );
  assert.ok(a.resources[0]!.size > 0);
  assert.ok(a.resources[0]!.changed.getTime() > Date.UTC(2020, 0));
  await assert.rejects(
    db.listCollection("tree", "none"),
    (e: unknown) => e instanceof UrdrError && e.code === "urdr:RES0001",
  );

  // The same tree as the HTTP API shows.
  const http = (await httpJson("/v1/databases/tree/collections/a")) as {
    collections: string[];
    resources: { name: string; kind: string; size: number }[];
  };
  assert.deepEqual(http.collections, a.collections);
  assert.deepEqual(
    http.resources.map((r) => [r.name, r.kind, r.size]),
    a.resources.map((r) => [r.name, r.kind, r.size]),
  );
  assert.deepEqual(await httpJson("/v1/databases"), dbs);
});

test("imports a folder tree, and again to bring it up to date", async () => {
  const dir = mkdtempSync(join(tmpdir(), "urdr-import-"));
  try {
    mkdirSync(join(dir, "1750"));
    mkdirSync(join(dir, "empty"));
    writeFileSync(join(dir, "index.xml"), "<letters/>");
    writeFileSync(join(dir, "1750", "a.xml"), '<letter n="1"/>');
    writeFileSync(join(dir, "1750", "broken.xml"), "<letter>");
    writeFileSync(join(dir, "README.md"), "not XML");
    writeFileSync(join(dir, "count.xq"), "count(collection())");
    await db.createDatabase("imported");
    await db.createCollection("imported", "corpus");

    const report = await importPath(db, dir, "imported", "corpus/letters");
    assert.equal(report.stored, 3);
    assert.equal(report.collections, 3);
    assert.deepEqual(report.skipped, ["README.md"]);
    assert.deepEqual(
      report.failed.map((f) => [f.path, (f.error as UrdrError).code]),
      [["1750/broken.xml", "urdr:DOC0001"]],
    );
    assert.equal(report.bulk, false);
    assert.deepEqual((await db.listCollection("imported", "corpus/letters")).collections, [
      "corpus/letters/1750",
      "corpus/letters/empty",
    ]);
    assert.deepEqual(await db.queryJson('collection("imported/corpus/letters/1750")/letter/@n/string()'), ["1"]);
    const top = await db.listCollection("imported", "corpus/letters");
    assert.deepEqual(
      top.resources.map((r) => [r.name, r.kind]),
      [
        ["count.xq", "binary"],
        ["index.xml", "xml"],
      ],
    );

    // Again, with a file changed: it is replaced, nothing is created.
    writeFileSync(join(dir, "1750", "a.xml"), '<letter n="2"/>');
    const again = await importPath(db, dir, "imported", "corpus/letters", { bulk: "always" });
    assert.equal(again.collections, 0);
    assert.equal(again.bulk, true);
    assert.equal(again.buildLeftToServer, false);
    assert.deepEqual(await db.queryJson('collection("imported/corpus/letters/1750")/letter/@n/string()'), ["2"]);

    // A folder needs the collection's parent to exist.
    await assert.rejects(importPath(db, dir, "imported", "none/letters"), (e: unknown) => e instanceof UrdrError);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

/** A GET on the HTTP API as admin, answered in JSON. */
function httpJson(path: string): Promise<unknown> {
  const auth = `Basic ${Buffer.from(`admin:${PASSWORD}`).toString("base64")}`;
  return new Promise((resolve, reject) => {
    const req = httpsRequest(
      {
        host: "127.0.0.1",
        servername: "localhost",
        port: server.port,
        ca: server.ca,
        path,
        headers: { authorization: auth, accept: "application/json" },
      },
      (res) => {
        const parts: Buffer[] = [];
        res.on("data", (c: Buffer) => parts.push(c));
        res.on("end", () => {
          if (res.statusCode !== 200) reject(new Error(`${path}: ${res.statusCode}`));
          else resolve(JSON.parse(Buffer.concat(parts).toString("utf8")));
        });
      },
    );
    req.on("error", reject);
    req.end();
  });
}

test("backs up, restores under a new name and deletes backups", async () => {
  await db.createDatabase("journal");
  await db.createCollection("journal", "days");
  await db.storeDocument("journal", "days/1.xml", '<day n="1"/>', { mode: "create" });

  const backup = await db.backupDatabase("journal");
  assert.equal(backup.database, "journal");
  assert.ok(backup.records > 0 && backup.bytes > 0, JSON.stringify(backup));
  assert.ok(Math.abs(backup.created.getTime() - Date.now()) < 60_000);
  assert.deepEqual(await db.listBackups("journal"), [backup]);

  // Later changes stay out of the backup.
  await db.storeDocument("journal", "days/2.xml", '<day n="2"/>', { mode: "create" });
  await assert.rejects(
    db.restoreDatabase("journal", backup.id, "journal"),
    (e: unknown) => e instanceof UrdrError && e.code === "urdr:RES0002",
  );
  await db.restoreDatabase("journal", backup.id, "journal-restored");
  assert.equal(await db.retrieveDocumentText("journal-restored", "days/1.xml"), '<day n="1"/>');
  await assert.rejects(
    db.retrieveDocument("journal-restored", "days/2.xml"),
    (e: unknown) => e instanceof UrdrError && e.code === "urdr:RES0001",
  );

  await db.deleteBackup("journal", backup.id);
  assert.deepEqual(await db.listBackups("journal"), []);
  await assert.rejects(
    db.deleteBackup("journal", backup.id),
    (e: unknown) => e instanceof UrdrError && e.code === "urdr:RES0001",
  );
});

test("downloads a backup and uploads it again", async () => {
  await db.createDatabase("ledger");
  await db.createCollection("ledger", "days");
  // Large enough for several pieces, some in flight at once.
  const big = `<days>${Array.from({ length: 60_000 }, (_, n) => `<day n="${n}">entry</day>`).join("")}</days>`;
  await db.storeDocument("ledger", "days/all.xml", big, { mode: "create" });
  const backup = await db.backupDatabase("ledger");
  const files = await db.backupFiles("ledger", backup.id);
  assert.ok(files.some((f) => f.path === "backup.json"), JSON.stringify(files));
  assert.equal(files.reduce((n, f) => n + f.size, 0), backup.bytes);

  const dir = mkdtempSync(join(tmpdir(), "urdr-backup-"));
  try {
    const folder = join(dir, "copy");
    const got = await downloadBackup(db, "ledger", backup.id, folder);
    assert.deepEqual(got, { folder, files: files.length, bytes: backup.bytes });
    const manifest = await db.readBackupFile("ledger", backup.id, "backup.json", 0, 1 << 20);
    assert.deepEqual(new Uint8Array(readFileSync(join(folder, "backup.json"))), manifest);
    await assert.rejects(downloadBackup(db, "ledger", backup.id, folder), /not empty/);

    const uploaded = await uploadBackup(db, folder, "ledger-copy");
    assert.equal(uploaded.database, "ledger-copy");
    assert.equal(uploaded.id, backup.id);
    assert.equal(uploaded.records, backup.records);
    await db.restoreDatabase("ledger-copy", uploaded.id, "ledger-copy");
    assert.equal(sameMarkup(await db.retrieveDocumentText("ledger-copy", "days/all.xml")), sameMarkup(big));

    // A stray file is no part of a backup; nothing is kept of it.
    writeFileSync(join(folder, "stray.txt"), "x");
    await assert.rejects(uploadBackup(db, folder, "ledger-copy"), /no part of a backup/);
    assert.equal((await db.listBackups("ledger-copy")).length, 1);
    rmSync(join(folder, "stray.txt"));
    writeFileSync(join(folder, "backup.json"), "not json");
    await assert.rejects(
      uploadBackup(db, folder, "ledger-copy"),
      (e: unknown) => e instanceof UrdrError && e.code === "urdr:RES0003",
    );
    assert.equal((await db.listBackups("ledger-copy")).length, 1);
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("reads the server log", async () => {
  const before = await db.readServerLog();
  await db.createDatabase("logbook");
  await assert.rejects(db.dropDatabase("no-such-database"));
  const { entries, lastId } = await db.readServerLog(before.lastId);
  assert.deepEqual(
    entries.map((e) => [e.request, e.database, e.outcome, e.code]),
    [
      ["CreateDatabase", "logbook", "ok", undefined],
      ["DropDatabase", "no-such-database", "error", "urdr:RES0001"],
    ],
  );
  assert.equal(lastId, entries[1]!.id);
  assert.equal(entries[0]!.user, "admin");
  assert.ok(Math.abs(entries[0]!.started.getTime() - Date.now()) < 60_000);
  // Reading the log is not logged, and the first entry is this client's login.
  assert.deepEqual((await db.readServerLog(lastId)).entries, []);
  const first = (await db.readServerLog(0, 1_000_000)).entries[0]!;
  assert.equal(first.request, "Login");
  assert.equal(first.outcome, "ok");
  const newest = await db.readServerLog(0, 1);
  assert.deepEqual(newest.entries.map((e) => e.id), [lastId]);
});

test("reads the server's metrics and health", async () => {
  await db.createDatabase("measured");
  const m = await db.readMetrics();
  await db.dropDatabase("measured");
  assert.ok(m.databases.some((d) => d.database === "measured"));
  for (const d of m.databases) {
    assert.equal(d.writable, true, d.database);
    assert.ok(d.logBytes !== undefined && d.logBytes <= d.bytes, d.database);
  }
  assert.deepEqual(m.disks.map((d) => d.folder), ["databases", "backups"]);
  for (const d of m.disks) assert.ok(d.sizeBytes > 0 && d.freeBytes <= d.sizeBytes);
  if (process.platform === "linux") assert.ok(m.memoryBytes! > 0);
});

test("runs a stylesheet and returns every result", async () => {
  await db.createDatabase("xslt");
  await db.createCollection("xslt", "c");
  await db.storeDocument("xslt", "c/e.xml", "<entry><form>water</form></entry>");
  await db.storeDocument(
    "xslt",
    "c/s.xsl",
    `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
       <xsl:param name="title" select="'Entry'"/>
       <xsl:output method="text"/>
       <xsl:template match="/"><xsl:value-of select="$title"/>: <xsl:value-of select="entry/form"/>
         <xsl:result-document href="form.txt" method="text"><xsl:value-of select="entry/form"/></xsl:result-document>
       </xsl:template>
     </xsl:stylesheet>`,
  );
  const results = await db.transform(
    { database: "xslt", path: "c/s.xsl" },
    { source: { database: "xslt", path: "c/e.xml" }, parameters: { title: "Headword" } },
  );
  assert.equal(results.length, 2);
  assert.equal(results[0]!.href, "");
  assert.equal(results[0]!.mediaType, "text/plain");
  assert.equal(results[0]!.text().trim(), "Headword: water");
  assert.equal(results[1]!.href, "form.txt");
  assert.equal(results[1]!.text(), "water");
  // A parameter in a namespace is named Q{uri}local.
  const named = await db.transform(
    {
      text: `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform" xmlns:p="urn:p">
         <xsl:param name="p:title"/>
         <xsl:output method="text"/>
         <xsl:template name="xsl:initial-template"><xsl:value-of select="$p:title"/></xsl:template>
       </xsl:stylesheet>`,
    },
    { parameters: { "Q{urn:p}title": "Namespaced" } },
  );
  assert.equal(named[0]!.text(), "Namespaced");

  await assert.rejects(
    db.transform({ database: "xslt", path: "c/missing.xsl" }, { source: { text: "<r/>" } }),
    (e: unknown) => e instanceof UrdrError && e.code === "urdr:RES0001",
  );

  // Messages, also when a failed xsl:assert stops the run.
  const sheet = {
    database: "xslt",
    path: "c/m.xsl",
    text: `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
      <xsl:template name="xsl:initial-template">
        <xsl:message>looking at <b>water</b></xsl:message>
        <xsl:assert test="false()">no senses</xsl:assert><r/>
      </xsl:template></xsl:stylesheet>`,
  };
  const messages: string[] = [];
  await db.transform(sheet, { onMessage: (m) => messages.push(m) });
  assert.deepEqual(messages, ["looking at <b>water</b>"]);
  messages.length = 0;
  await assert.rejects(
    db.transform(sheet, { assertions: true, onMessage: (m) => messages.push(m) }),
    (e: unknown) => e instanceof UrdrError && e.code === "err:XTMM9001",
  );
  assert.deepEqual(messages, ["looking at <b>water</b>", "no senses"]);
});

test("checks a text against the schema it names, in pieces when long", async () => {
  await db.createDatabase("checks");
  await db.createCollection("checks", "c");
  await db.storeDocument(
    "checks",
    "c/s.xsd",
    `<xs:schema xmlns:xs="http://www.w3.org/2001/XMLSchema">
       <xs:element name="list"><xs:complexType><xs:sequence>
         <xs:element name="n" type="xs:integer" maxOccurs="unbounded"/>
       </xs:sequence></xs:complexType></xs:element></xs:schema>`,
  );
  const head = `<list xmlns:xsi="http://www.w3.org/2001/XMLSchema-instance" xsi:noNamespaceSchemaLocation="s.xsd">`;
  // Larger than one frame, so it goes in pieces.
  const many = "<n>1</n>".repeat(200_000);
  const ok = await db.validate("checks", "c/new.xml", `${head}${many}</list>`);
  assert.equal(ok.status, "valid", JSON.stringify(ok));
  assert.deepEqual(ok.schemas, ["/checks/c/s.xsd"]);

  const bad = await db.validate("checks", "c/new.xml", `${head}<n>1</n><n>x</n></list>`);
  assert.equal(bad.status, "invalid");
  assert.equal(bad.issues[0]?.path, "/list[1]/n[2]");

  const none = await db.validate("checks", "c/new.xml", "<list/>");
  assert.equal(none.status, "no-schema");
  assert.match(none.note, /names no schema/);

  await assert.rejects(
    db.validate("checks", "c/new.xml", "<list>"),
    (e: unknown) => e instanceof UrdrError && e.code === "urdr:DOC0001",
  );
});

test("checks a text against RELAX NG with embedded Schematron, and a DTD", async () => {
  await db.createDatabase("languages");
  await db.createCollection("languages", "c");
  await db.storeDocument(
    "languages",
    "c/s.rng",
    `<grammar xmlns="http://relaxng.org/ns/structure/1.0" xmlns:sch="http://purl.oclc.org/dsdl/schematron">
       <start><element name="list"><oneOrMore><element name="n"><text/>
         <sch:pattern><sch:rule context="n">
           <sch:report role="warning" test="number(.) gt 100">large</sch:report>
         </sch:rule></sch:pattern>
       </element></oneOrMore></element></start></grammar>`,
  );
  const pi = `<?xml-model href="s.rng" schematypens="http://relaxng.org/ns/structure/1.0"?>`;
  const warned = await db.validate("languages", "c/new.xml", `${pi}<list><n>500</n></list>`);
  assert.equal(warned.status, "valid", JSON.stringify(warned));
  assert.deepEqual(warned.languages, ["relax-ng", "schematron"]);
  assert.equal(warned.issues[0]?.severity, "warning");
  assert.equal(warned.issues[0]?.path, "/list[1]/n[1]");

  const bad = await db.validate("languages", "c/new.xml", `${pi}<list/>`);
  assert.equal(bad.status, "invalid");
  assert.equal(bad.issues[0]?.language, "relax-ng");
  assert.equal(bad.issues[0]?.severity, "error");

  await db.storeBinary("languages", "c/l.dtd", "<!ELEMENT list (n*)><!ELEMENT n (#PCDATA)>");
  const dtd = await db.validate("languages", "c/new.xml", `<!DOCTYPE list SYSTEM "l.dtd"><list><m/></list>`);
  assert.equal(dtd.status, "invalid", JSON.stringify(dtd));
  assert.deepEqual(dtd.languages, ["dtd"]);
  assert.deepEqual(dtd.schemas, ["/languages/c/l.dtd"]);
});

test("lists schemas on plain http for the user to agree to", async () => {
  await db.createDatabase("plainhttp");
  await db.createCollection("plainhttp", "c");
  const text = `<?xml-model href="http://tei-c.org/release/tei_all.rng" schematypens="http://relaxng.org/ns/structure/1.0"?><TEI/>`;
  const report = await db.validate("plainhttp", "c/t.xml", text);
  assert.equal(report.status, "no-schema", JSON.stringify(report));
  assert.deepEqual(report.httpSchemas, ["http://tei-c.org/release/tei_all.rng"]);
  assert.match(report.note, /plain http/);
  const outline = await db.describeSchema("plainhttp", "c/t.xml", text);
  assert.equal(outline.found, false);
  assert.deepEqual(outline.httpSchemas, ["http://tei-c.org/release/tei_all.rng"]);
});
