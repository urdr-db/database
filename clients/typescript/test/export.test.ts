// The names an export gives files and the manifest it writes, which must
// match the Rust client's (`urdr-client/src/export.rs`).
import { test } from "node:test";
import assert from "node:assert/strict";
import { exportFileName, MAX_FILE_NAME, parseManifest, shortenedFileName } from "../src/export.js";

test("file names match the Rust client's", () => {
  for (const [name, top, file] of [
    ["a.xml", false, "a.xml"],
    ["Dopis 12.xml", false, "Dopis 12.xml"],
    ["vše.xml", false, "vše.xml"],
    ["a:b?.xml", false, "a%3Ab%3F.xml"],
    ["100%.xml", false, "100%25.xml"],
    ["back\\slash", false, "back%5Cslash"],
    [".hidden.xml", false, "%2Ehidden.xml"],
    ["end.", false, "end%2E"],
    ["end ", false, "end%20"],
    ["con", false, "%63on"],
    ["NUL.xml", false, "%4EUL.xml"],
    ["console.xml", false, "console.xml"],
    ["urdr-export.json", true, "%75rdr-export.json"],
    ["urdr-export.json", false, "urdr-export.json"],
    ["urdr-export.json.part", true, "%75rdr-export.json.part"],
    ["urdr-export.xml", true, "urdr-export.xml"],
    ["Urdr-Export.JSON", true, "%55rdr-Export.JSON"],
    ["tab\there", false, "tab%09here"],
  ] as const) {
    assert.equal(exportFileName(name, top), file, name);
  }
});

test("long names are cut without splitting a character or an escape", () => {
  const full = exportFileName("é".repeat(120) + ":".repeat(10), false);
  const cut = shortenedFileName(full, "%~1");
  assert.ok(new TextEncoder().encode(cut).length <= MAX_FILE_NAME);
  const body = cut.slice(0, -3);
  assert.ok(full.startsWith(body));
  assert.match(full.slice(body.length), /^(%|é)/);
});

test("manifests stay inside their folder", () => {
  const ok = parseManifest(
    JSON.stringify({
      format: "urdr-export",
      version: 1,
      database: "d",
      collection: "",
      collections: [{ path: "c", file: "c" }],
      resources: [{ path: "c/a:b", file: "c/a%3Ab", kind: "binary", size: 2 }],
    }),
  );
  assert.equal(ok?.resources[0]?.path, "c/a:b");
  assert.equal(ok?.resources[0]?.kind, "binary");
  for (const file of ["../../etc/passwd", "/abs", "C:/x", "a\\..\\b", "a//b"]) {
    assert.throws(
      () =>
        parseManifest(
          JSON.stringify({ format: "urdr-export", version: 1, resources: [{ path: "c/a", file, kind: "xml" }] }),
        ),
      /not inside/,
      file,
    );
  }
  assert.equal(parseManifest("not json"), undefined);
  assert.equal(parseManifest('{"name": "pkg"}'), undefined);
  assert.throws(() => parseManifest('{"format": "urdr-export", "version": 2}'), /newer build/);
});
