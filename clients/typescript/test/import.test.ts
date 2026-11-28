// Folder import against a stand-in for the server: which collections and
// documents it asks for, in what order, and what it reports.
import { test } from "node:test";
import assert from "node:assert/strict";
import { mkdtempSync, mkdirSync, rmSync, symlinkSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { importEntries, importKind, type ImportEntry, type ImportTarget } from "../src/import.js";
import { readFolder } from "../src/node.js";
import { ConnectionClosedError, UrdrError } from "../src/errors.js";
import { v1 } from "../src/frame.js";
import { create } from "@bufbuild/protobuf";

const urdr = (local: string, fatal = false) => new UrdrError("urn:urdr:errors", "urdr", local, local, undefined, fatal);

/** Records every request; `refuse` answers some with an error. */
function server(refuse: (request: string) => Error | undefined = () => undefined) {
  const log: string[] = [];
  const collections = new Set<string>(["c"]);
  let inFlight = 0;
  let mostInFlight = 0;
  const answer = (request: string) => {
    log.push(request);
    const e = refuse(request);
    return e ? Promise.reject(e) : Promise.resolve();
  };
  const target: ImportTarget = {
    async createCollection(database, path) {
      await answer(`create ${database}/${path}`);
      if (collections.has(path)) throw urdr("RES0002");
      collections.add(path);
    },
    deferValueIndex: (database, path) => answer(`defer ${database}/${path}`),
    async storeDocument(database, path) {
      inFlight++;
      mostInFlight = Math.max(mostInFlight, inFlight);
      try {
        await new Promise((r) => setTimeout(r, 1));
        await answer(`store ${database}/${path}`);
        return "v1";
      } finally {
        inFlight--;
      }
    },
    async storeBinary(database, path) {
      await answer(`binary ${database}/${path}`);
      return "v1";
    },
    async listCollection(database, path) {
      await answer(`list ${database}/${path}`);
      return { collections: [...collections].filter((c) => !c.includes("/")).sort() };
    },
    buildValueIndexes: (database, path) => answer(`build ${database}/${path}`),
    async compactDatabase(name) {
      await answer(`compact ${name}`);
      return create(v1.DatabaseCompactedSchema, {});
    },
  };
  return { target, log, mostInFlight: () => mostInFlight };
}

const file = (path: string, text = "<a/>", size = text.length): ImportEntry => ({
  path,
  size,
  read: async () => new TextEncoder().encode(text),
});

test("stores files before sub-folders, in name order, creating collections", async () => {
  const s = server();
  const report = await importEntries(s.target, "db", "/c/letters/", [
    file("b/2.xml"),
    file("z.xml"),
    file("a.XML"),
    file("notes.txt"),
    { kind: "folder", path: "empty" },
    file("b/1.xml"),
    { kind: "skip", path: "link.xml" },
  ]);
  assert.deepEqual(s.log, [
    "create db/c/letters",
    "store db/c/letters/a.XML",
    "store db/c/letters/z.xml",
    "create db/c/letters/b",
    "create db/c/letters/empty",
    "store db/c/letters/b/1.xml",
    "store db/c/letters/b/2.xml",
  ]);
  assert.equal(report.stored, 4);
  assert.equal(report.bytes, 16);
  assert.equal(report.collections, 3);
  assert.deepEqual(report.skipped.sort(), ["link.xml", "notes.txt"]);
  assert.deepEqual(report.failed, []);
  assert.equal(report.bulk, false);
  assert.equal(report.compacted, undefined);
  assert.equal(s.mostInFlight(), 2);
});

test("an existing collection is reused, and a refused file does not stop the import", async () => {
  const s = server((r) => (r === "store db/c/bad.xml" ? urdr("XQDY0021") : undefined));
  const progress: number[] = [];
  const report = await importEntries(s.target, "db", "c", [file("bad.xml"), file("good.xml")], {
    onProgress: (p) => progress.push(p.stored + p.failed),
  });
  assert.equal(report.collections, 0);
  assert.equal(report.stored, 1);
  assert.equal(report.failed.length, 1);
  assert.equal(report.failed[0].path, "bad.xml");
  assert.match(report.failed[0].error.message, /XQDY0021/);
  assert.deepEqual(progress, [1, 2]);
});

test("a folder the server refuses is reported and its files are not sent", async () => {
  const s = server((r) => (r === "create db/c/x/no" ? urdr("PERM0001") : undefined));
  const report = await importEntries(s.target, "db", "c/x", [file("no/1.xml"), file("yes/1.xml")]);
  assert.deepEqual(
    report.failed.map((f) => f.path),
    ["no"],
  );
  assert.ok(!s.log.includes("store db/c/x/no/1.xml"));
  assert.ok(s.log.includes("store db/c/x/yes/1.xml"));
});

test("the target collection refused ends the import", async () => {
  const s = server((r) => (r.startsWith("create") ? urdr("PERM0001") : undefined));
  await assert.rejects(importEntries(s.target, "db", "c/x", [file("1.xml")]), /PERM0001/);
});

test("a lost connection ends the import", async () => {
  const s = server((r) => (r === "store db/c/2.xml" ? new ConnectionClosedError() : undefined));
  await assert.rejects(
    importEntries(s.target, "db", "c", [file("1.xml"), file("2.xml"), file("3.xml"), file("4.xml")]),
    ConnectionClosedError,
  );
  assert.ok(!s.log.includes("store db/c/4.xml"));
});

test("a big import defers the value index, builds it and compacts", async () => {
  const s = server();
  const big = 16 * 1024 * 1024;
  const report = await importEntries(s.target, "db", "c", [file("big.xml", "<a/>", big), file("sub/1.xml")]);
  assert.equal(report.bulk, true);
  assert.deepEqual(s.log, ["create db/c", "defer db/c", "store db/c/big.xml", "create db/c/sub", "defer db/c/sub", "store db/c/sub/1.xml", "build db/c"]);
  // Only 4 + 4 bytes were stored, so no compaction in "auto" mode.
  const again = server();
  const forced = await importEntries(again.target, "db", "c", [file("1.xml")], { bulk: "always", compaction: "always" });
  assert.equal(forced.bulk, true);
  assert.ok(forced.compacted);
  assert.deepEqual(again.log.slice(-2), ["build db/c", "compact db"]);
});

test("without manage, an automatic build is left to the server", async () => {
  const s = server((r) => (r.startsWith("build") ? urdr("PERM0001") : undefined));
  const report = await importEntries(s.target, "db", "c", [file("big.xml", "<a/>", 16 * 1024 * 1024)]);
  assert.equal(report.buildLeftToServer, true);
  await assert.rejects(importEntries(s.target, "db", "c", [file("1.xml")], { bulk: "always" }), /PERM0001/);
});

test("a kind chooser stores other files, some byte for byte", async () => {
  const s = server();
  const report = await importEntries(s.target, "db", "c", [file("a.xsd"), file("q.xq", "1"), file("n.txt")], {
    kind: (p) => (p.endsWith(".xq") ? "binary" : p.endsWith(".xsd") ? "xml" : "skip"),
  });
  assert.deepEqual([...s.log].sort(), ["binary db/c/q.xq", "create db/c", "store db/c/a.xsd"]);
  assert.equal(report.stored, 2);
  assert.deepEqual(report.skipped, ["n.txt"]);
});

test("by default schemas and stylesheets are XML, query files binary", () => {
  assert.equal(importKind("a/b.XML"), "xml");
  assert.equal(importKind("tei.xsd"), "xml");
  assert.equal(importKind("t.xslt"), "xml");
  assert.equal(importKind("m.xqm"), "binary");
  assert.equal(importKind("p.xpath"), "binary");
  assert.equal(importKind("README.md"), "skip");
  assert.equal(importKind("xml"), "skip");
  assert.equal(importKind("a.xml/b"), "skip");
});

test("with all, other files are binary and hidden ones skipped", () => {
  assert.equal(importKind("facs/p1.jpg", { all: true }), "binary");
  assert.equal(importKind("LICENSE", { all: true }), "binary");
  assert.equal(importKind("a.xml", { all: true }), "xml");
  assert.equal(importKind("m.xqm", { all: true }), "binary");
  assert.equal(importKind(".DS_Store", { all: true }), "skip");
  assert.equal(importKind("x/Thumbs.db", { all: true }), "skip");
  assert.equal(importKind("desktop.ini", { all: true }), "skip");
  assert.equal(importKind("facs/p1.jpg"), "skip");
});

test("eXist-db backup descriptors are skipped, and all stores the other files", async () => {
  const contents = '<collection xmlns="http://exist.sourceforge.net/NS/exist" name="/db/c"/>';
  const entries = (): ImportEntry[] => [
    file("1.xml"),
    file("__contents__.xml", contents),
    file("facs/p1.jpg", "jpeg"),
    file(".DS_Store", "x"),
    { kind: "folder", path: ".git" },
    file(".git/objects/ab/cd", "x"),
  ];
  const known = server();
  const r1 = await importEntries(known.target, "db", "c", entries());
  assert.equal(r1.stored, 1);
  assert.deepEqual(r1.skipped.sort(), [".DS_Store", ".git/objects/ab/cd", "__contents__.xml", "facs/p1.jpg"]);

  const s = server();
  const r2 = await importEntries(s.target, "db", "c", entries(), { all: true });
  assert.equal(r2.stored, 2);
  assert.deepEqual(r2.skipped.sort(), [".DS_Store", ".git", "__contents__.xml"]);
  assert.ok(s.log.includes("binary db/c/facs/p1.jpg"));
  assert.ok(!s.log.some((l) => l.includes(".git")));
  // A file merely named like a descriptor is stored.
  const own = server();
  const r3 = await importEntries(own.target, "db", "c", [file("__contents__.xml", "<toc/>")]);
  assert.equal(r3.stored, 1);
});

test("paths that leave the folder are refused", async () => {
  const s = server();
  const report = await importEntries(s.target, "db", "c", [file("../1.xml"), file("a/./2.xml")]);
  assert.equal(report.failed.length, 2);
  assert.equal(report.stored, 0);
});

test("an aborted import stops before the next file", async () => {
  const s = server();
  const stop = new AbortController();
  await assert.rejects(
    importEntries(s.target, "db", "c", [file("1.xml"), file("2.xml"), file("3.xml")], {
      signal: stop.signal,
      onProgress: () => stop.abort(new Error("stopped")),
    }),
    /stopped/,
  );
  assert.ok(!s.log.includes("store db/c/3.xml"));
});

test("reads a folder from disk without following links", async () => {
  const dir = mkdtempSync(join(tmpdir(), "urdr-import-"));
  try {
    mkdirSync(join(dir, "sub", "deeper"), { recursive: true });
    mkdirSync(join(dir, "empty"));
    writeFileSync(join(dir, "a.xml"), "<a/>");
    writeFileSync(join(dir, "sub", "b.xml"), "<bb/>");
    writeFileSync(join(dir, "readme.md"), "hi");
    let linked = true;
    try {
      symlinkSync(join(dir, "a.xml"), join(dir, "link.xml"));
    } catch {
      linked = false; // Windows without the right to make links.
    }
    const entries = await readFolder(dir);
    const shown = entries.map((e) => `${e.kind ?? "file"} ${e.path}`).sort();
    assert.deepEqual(
      shown,
      [
        "file a.xml",
        "file readme.md",
        "file sub/b.xml",
        "folder empty",
        "folder sub",
        "folder sub/deeper",
        ...(linked ? ["skip link.xml"] : []),
      ].sort(),
    );
    const b = entries.find((e) => e.path === "sub/b.xml");
    assert.ok(b && b.kind !== "folder" && b.kind !== "skip");
    assert.equal(b.size, 5);
    assert.equal(new TextDecoder().decode(await b.read()), "<bb/>");
    assert.deepEqual(
      (await readFolder(join(dir, "a.xml"))).map((e) => e.path),
      ["a.xml"],
    );
  } finally {
    rmSync(dir, { recursive: true, force: true });
  }
});

test("an export's folder is imported as its manifest lists it", async () => {
  const s = server();
  const manifest = {
    format: "urdr-export",
    version: 1,
    database: "ed",
    collection: "",
    collections: [
      { path: "letters", file: "letters" },
      { path: "a:b", file: "a%3Ab" },
      { path: "empty", file: "empty" },
    ],
    resources: [
      { path: "letters/con.xml", file: "letters/%63on.xml", kind: "xml", size: 4 },
      { path: "letters/scan", file: "letters/scan", kind: "binary", size: 2 },
      { path: "letters/entry1", file: "letters/entry1", kind: "xml", size: 4 },
      { path: "a:b/gone.xml", file: "a%3Ab/gone.xml", kind: "xml", size: 4 },
    ],
  };
  const report = await importEntries(s.target, "copy", "/", [
    file("urdr-export.json", JSON.stringify(manifest)),
    file("letters/%63on.xml"),
    file("letters/scan", "\x89P"),
    file("letters/entry1"),
    // Not listed, so not imported.
    file("letters/extra.xml"),
  ]);
  assert.equal(report.stored, 3);
  assert.deepEqual(
    report.failed.map((f) => f.path),
    ["a%3Ab/gone.xml"],
  );
  // Stores in flight may be answered in any order.
  assert.deepEqual(s.log.slice(0, 4), ["list copy/", "create copy/a:b", "create copy/empty", "create copy/letters"]);
  assert.deepEqual(s.log.slice(4).sort(), [
    "binary copy/letters/scan",
    "store copy/letters/con.xml",
    "store copy/letters/entry1",
  ]);
});

test("a file of that name that is not a manifest is imported as any other", async () => {
  const s = server();
  const report = await importEntries(s.target, "d", "c", [file("urdr-export.json", '{"name": "pkg"}'), file("a.xml")], {
    all: true,
  });
  assert.equal(report.stored, 2);
  assert.ok(s.log.includes("binary d/c/urdr-export.json"), s.log.join("\n"));
});

test("a manifest from a newer build ends the import before anything is stored", async () => {
  const s = server();
  await assert.rejects(
    importEntries(s.target, "d", "c", [file("urdr-export.json", '{"format": "urdr-export", "version": 2}'), file("a.xml")]),
    /newer build/,
  );
  assert.deepEqual(s.log, []);
});

test("at the top level, folders become collections and files fail", async () => {
  const s = server();
  const report = await importEntries(s.target, "d", "", [file("loose.xml"), file("top/a.xml")]);
  assert.equal(report.stored, 1);
  assert.deepEqual(
    report.failed.map((f) => f.path),
    ["loose.xml"],
  );
  assert.deepEqual(s.log, ["list d/", "create d/top", "store d/top/a.xml"]);
});
