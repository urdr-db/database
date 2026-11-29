// Loads the module `cargo xtask build-wasm <dir>` wrote, as Urðr Studio
// does, and checks one document through the browser's conversation:
// first the check asks for the schema, then it uses it. Runs one
// stylesheet the same way (decision `offline-transform`): first the run
// asks for the module it includes, then it uses it. Runs functions and
// templates nested close to the call limit, which the module's stack must
// hold, and past it, which must end in the limit's error. Also fails when the
// compressed module grows past the budget Studio was promised.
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

const sheet = {
  stylesheet: `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
    <xsl:include href="parts.xsl"/><xsl:output method="text"/></xsl:stylesheet>`,
  base: "project:/main.xsl",
  source: "<a n='2'/>",
  files: {},
  now: { millis: Date.now(), offset: -new Date().getTimezoneOffset() },
};
const run1 = JSON.parse(glue.transform(JSON.stringify(sheet)));
if (run1.error?.code !== "XTSE0165" || run1.needed[0] !== "project:/parts.xsl") fail(`first run: ${JSON.stringify(run1)}`);
sheet.files["project:/parts.xsl"] = `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform">
  <xsl:template match="a"><xsl:message>n is <xsl:value-of select="@n"/></xsl:message><xsl:value-of select="@n * 21"/></xsl:template></xsl:stylesheet>`;
const run2 = JSON.parse(glue.transform(JSON.stringify(sheet)));
if (run2.outputs?.[0]?.text !== "42" || run2.messages[0] !== "n is 2") fail(`second run: ${JSON.stringify(run2)}`);

// Calls nested close to the limit of 200, and past it.
const deep = (body, n) => ({
  stylesheet: `<xsl:stylesheet version="3.0" xmlns:xsl="http://www.w3.org/1999/XSL/Transform" xmlns:f="urn:f">${body}</xsl:stylesheet>`,
  base: "project:/deep.xsl",
  initialTemplate: "main",
  files: {},
  now: { millis: Date.now(), offset: 0 },
  parameters: { n: String(n) },
});
const recursion = {
  function: `<xsl:param name="n"/><xsl:function name="f:r"><xsl:param name="n"/><xsl:sequence select="if ($n le 0) then 0 else 1 + f:r($n - 1)"/></xsl:function>
    <xsl:template name="main"><xsl:value-of select="f:r(xs:integer($n))" xmlns:xs="http://www.w3.org/2001/XMLSchema"/></xsl:template>`,
  template: `<xsl:param name="n"/><xsl:template name="main"><xsl:call-template name="r"><xsl:with-param name="n" select="number($n)"/></xsl:call-template></xsl:template>
    <xsl:template name="r"><xsl:param name="n"/><xsl:choose><xsl:when test="$n le 0">done</xsl:when><xsl:otherwise><xsl:call-template name="r"><xsl:with-param name="n" select="$n - 1"/></xsl:call-template></xsl:otherwise></xsl:choose></xsl:template>`,
};
for (const [kind, body] of Object.entries(recursion)) {
  const run = (n) => {
    try {
      return JSON.parse(glue.transform(JSON.stringify(deep(body, n))));
    } catch (e) {
      fail(`${kind}s nested ${n} deep: ${e}`);
    }
  };
  const near = run(190);
  if (near.error) fail(`${kind}s nested 190 deep: ${JSON.stringify(near.error)}`);
  const past = run(1000);
  if (past.error?.code !== "LIMT0002") fail(`${kind}s nested 1000 deep: ${JSON.stringify(past).slice(0, 300)}`);
}

const gzipped = gzipSync(bytes, { level: 9 }).length;
// 3.5 MiB since the speed build of the checking crates (decision
// `offline-validation`).
const budget = 3.5 * 1024 * 1024;
console.log(`module: ${(bytes.length / 1048576).toFixed(2)} MiB, ${(gzipped / 1048576).toFixed(2)} MiB compressed (budget ${budget / 1048576} MiB)`);
if (gzipped > budget) fail("the module is over its size budget");
console.log("the validator and transform module works");
