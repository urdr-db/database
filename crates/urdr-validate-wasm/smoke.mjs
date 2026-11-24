// Loads the module `cargo xtask build-wasm <dir>` wrote, as Urðr Studio
// does, and checks one document through the browser's conversation:
// first the check asks for the schema, then it uses it. Also fails when
// the compressed module grows past the budget Studio was promised.
// Usage: node smoke.mjs <dir>
import { readFileSync } from "node:fs";
import { gzipSync } from "node:zlib";
import { pathToFileURL } from "node:url";
import { join, resolve } from "node:path";

const dir = resolve(process.argv[2] ?? ".");
const glue = await import(pathToFileURL(join(dir, "urdr_validate_wasm.js")).href);
const bytes = readFileSync(join(dir, "urdr_validate_wasm_bg.wasm"));
glue.initSync({ module: bytes });

const grammar = `<grammar xmlns="http://relaxng.org/ns/structure/1.0" xmlns:sch="http://purl.oclc.org/dsdl/schematron">
  <start><element name="a">
    <sch:pattern><sch:rule context="a"><sch:assert test="@n castable as xs:integer">n must be a number</sch:assert></sch:rule></sch:pattern>
    <optional><attribute name="n"/></optional>
  </element></start></grammar>`;
const request = {
  document: `<?xml-model href="s.rng" schematypens="http://relaxng.org/ns/structure/1.0"?><a n="x"/>`,
  base: "project:/d.xml",
  files: {},
};
const fail = (message) => {
  console.error(message);
  process.exit(1);
};

const first = JSON.parse(glue.validate(JSON.stringify(request)));
if (first.status !== "no-schema" || first.needed[0] !== "project:/s.rng") fail(`first check: ${JSON.stringify(first)}`);
request.files["project:/s.rng"] = grammar;
const second = JSON.parse(glue.validate(JSON.stringify(request)));
const languages = second.languages.join(",");
if (second.status !== "invalid" || languages !== "relax-ng,schematron" || second.issues[0]?.message !== "n must be a number") {
  fail(`second check: ${JSON.stringify(second)}`);
}

const gzipped = gzipSync(bytes, { level: 9 }).length;
const budget = 3 * 1024 * 1024;
console.log(`module: ${(bytes.length / 1048576).toFixed(2)} MiB, ${(gzipped / 1048576).toFixed(2)} MiB compressed (budget ${budget / 1048576} MiB)`);
if (gzipped > budget) fail("the module is over its size budget");
console.log("the validator module works");
