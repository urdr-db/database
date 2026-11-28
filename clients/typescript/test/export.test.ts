// The names an export gives files and the manifest it writes, which must
// match the Rust client's (`urdr-client/src/export.rs`).
import { test } from "node:test";
import assert from "node:assert/strict";
import {
  exportFileName,
  exportedIndexes,
  MAX_FILE_NAME,
  parseManifest,
  rangeFromManifest,
  shortenedFileName,
} from "../src/export.js";
import type { CollectionIndexes } from "../src/client.js";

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

test("index settings are kept as the Rust client keeps them, and read back", () => {
  const all: CollectionIndexes[] = [
    { collection: "d", valueIndex: true, valueIndexDeferred: false, fullText: [], range: [] },
    {
      collection: "d/e",
      valueIndex: false,
      valueIndexDeferred: false,
      fullText: [
        { name: "w", units: ["//p"], inline: ["hi"], replaceInline: true, skip: [], language: "la", noLatinRules: true, lemmas: true },
      ],
      range: [{ name: "r", target: "//e/@when", fields: [{ expr: ".", type: "dateTime" }] }],
    },
    { collection: "dx", valueIndex: false, valueIndexDeferred: false, fullText: [], range: [] },
  ];
  const kept = exportedIndexes(all, "d");
  assert.equal(kept.length, 1);
  assert.equal(kept[0]?.collection, "e");
  assert.equal(kept[0]?.range[0]?.fields[0]?.type, "date_time");
  assert.equal(exportedIndexes(all, "").length, 2);
  const text = JSON.stringify({ format: "urdr-export", version: 1, indexes: kept });
  const back = parseManifest(text);
  assert.deepEqual(back?.indexes, kept);
  assert.deepEqual(rangeFromManifest(back!.indexes[0]!.range[0]!), { target: "//e/@when", fields: [{ expr: ".", type: "dateTime" }] });
  // Without index settings, a manifest has none; broken ones are refused.
  assert.deepEqual(parseManifest('{"format": "urdr-export", "version": 1}')?.indexes, []);
  const broken = structuredClone(kept);
  broken[0]!.range[0]!.fields[0]!.type = "colour";
  assert.throws(() => parseManifest(JSON.stringify({ format: "urdr-export", version: 1, indexes: broken })), /not complete/);
  assert.throws(
    () =>
      parseManifest(
        JSON.stringify({ format: "urdr-export", version: 1, indexes: [{ collection: "../up", full_text: [], range: [] }] }),
      ),
    /not inside/,
  );
});
