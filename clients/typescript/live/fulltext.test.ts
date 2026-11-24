// Full-text search scenarios (work package FT-03) against a live `urdr`
// server: a client declares a full-text index over the Haller fixture, then
// searches it with terms, phrases, prefixes, AND, OR and NOT, and gets hits
// in score order with highlighted snippets; an index with lemmas answers
// searches by lemma (FT-07).
import { after, before, test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { connect, UrdrError, type Client } from "../src/index.js";
import { PASSWORD, cleanup, init, serve, type LiveServer } from "./server.js";

const fixture = readFileSync(
  fileURLToPath(new URL("../../../../testdata/fixtures/haller1_0001-0017.xml", import.meta.url)),
);
const ENTRIES = "collection('dict/haller')//entry";
const EXAMPLES = "collection('dict/haller')//example";

let server: LiveServer;
let db: Client;

before(async () => {
  server = await serve(init());
  db = await connect({ port: server.port, ca: server.ca, username: "admin", password: PASSWORD });
  await db.createDatabase("dict");
  await db.createCollection("dict", "haller");
  await db.storeDocument("dict", "haller/haller1_0001-0017.xml", fixture, { mode: "create" });
  await db.createFullTextIndex("dict", "haller", "entries", {
    units: ["//entry", "//example"],
    language: "cs",
  });
});

after(async () => {
  db?.close();
  await server?.stop();
  if (server) cleanup(server.dataDir);
});

/** An XQuery string literal. */
const literal = (s: string) => `'${s.replace(/'/g, "''")}'`;

/** The `@num` of the entries `query` finds, in score order. */
async function entries(query: string, options = ""): Promise<string[]> {
  const extra = options ? `, ${options}` : "";
  return db.queryJson(`ft:search(${ENTRIES}, ${literal(query)}${extra}) ! string(@num)`) as Promise<string[]>;
}

/** The snippets of the first `limit` entries `query` finds. */
async function snippets(query: string, limit: number): Promise<string[]> {
  const q = literal(query);
  return db.queryJson(
    `ft:search(${ENTRIES}, ${q}, map { 'limit': ${limit} }) ! serialize(ft:snippet(., ${q}, map { 'width': 60 }))`,
  ) as Promise<string[]>;
}

test("declaring an index checks the definition and the name", async () => {
  for (const units of [[], ["//entry[1]"], ["entry"], ["//entry/@num"]]) {
    await assert.rejects(
      db.createFullTextIndex("dict", "haller", "bad", { units }),
      (e: unknown) => e instanceof UrdrError && e.code === "urdr:INDX0001",
      JSON.stringify(units),
    );
  }
  await assert.rejects(
    db.createFullTextIndex("dict", "haller", "entries", { units: ["//lemma"] }),
    (e: unknown) => e instanceof UrdrError && e.code === "urdr:RES0002",
  );
});

test("the index is listed as declared", async () => {
  const listed = await db.listIndexes("dict");
  assert.deepEqual(listed, [
    {
      collection: "haller",
      valueIndex: true,
      valueIndexDeferred: false,
      fullText: [
        {
          name: "entries",
          units: ["//entry", "//example"],
          inline: [],
          replaceInline: false,
          skip: [],
          language: "cs",
          noLatinRules: false,
          lemmas: false,
        },
      ],
      range: [],
    },
  ]);
  assert.deepEqual(await db.listIndexes("dict", "haller"), listed);
  await assert.rejects(
    db.listIndexes("dict", "nope"),
    (e: unknown) => e instanceof UrdrError && e.code === "urdr:RES0001",
  );
});

test("a word finds the entries that hold it, best first", async () => {
  assert.deepEqual(await entries("hvězda"), ["4", "12", "3", "13", "16", "5", "8", "10"]);
  const scores = (await db.queryJson(
    `ft:search(${ENTRIES}, 'hvězda') ! ft:score(.)`,
  )) as number[];
  assert.equal(scores.length, 8);
  assert.deepEqual([...scores].sort((a, b) => b - a), scores);
  assert.ok(scores.every((s) => s > 0));
  // Case and diacritics fold: the capitalised lemma matches too.
  assert.deepEqual(await entries("vesmír"), ["1", "3", "10"]);
  assert.deepEqual(await entries("VESMIR"), ["1", "3", "10"]);
});

test("a phrase finds its words next to each other", async () => {
  assert.deepEqual(await entries('"nebe a země"'), ["1"]);
  assert.deepEqual(await snippets('"nebe a země"', 1), [
    "<snippet>…, filos. makrokosmos <mark>nebe</mark> <mark>a</mark> <mark>země</mark> řidč. svět (celý,…</snippet>",
  ]);
});

test("AND, OR, NOT and prefixes combine", async () => {
  assert.deepEqual(await entries("nebe AND země"), ["1", "10"]);
  assert.deepEqual(await entries("nebe země"), ["1", "10"], "AND is implied");
  assert.deepEqual(await entries("měsíc OR slunce"), [
    "12", "17", "10", "13", "8", "16", "9", "15", "4", "3", "11", "2", "14",
  ]);
  const prefix = await entries("hvězd*");
  assert.deepEqual(prefix, ["4", "3", "1", "2", "5", "12", "7", "10", "9", "13", "16", "8", "14", "11"]);
  assert.deepEqual(await entries("hvězd* NOT slunce"), ["1", "2", "5", "7"]);
  assert.deepEqual(await entries("(měsíc OR slunce) AND hvězd*"), (await entries("(měsíc OR slunce) hvězd*")));
});

test("snippets highlight every matching word", async () => {
  assert.deepEqual(await snippets("hvězd*", 2), [
    "<snippet>4. astr. STÁLICE (= <mark>hvězda</mark> neměnící svou polohu…</snippet>",
    "<snippet>1 3 <mark>HVĚZDA</mark> , nebeské těleso zdrob. <mark>hvězdička</mark> , expr.…</snippet>",
  ]);
  assert.deepEqual(await snippets("měsíc OR slunce", 2), [
    "<snippet>12. 1. VÝCHOD <mark>SLUNCE</mark> (měsíce, hvězdy) vyjití…</snippet>",
    "<snippet>17. 1. <mark>MĚSÍC</mark> (náš m., astr, <mark>Měsíc</mark>; m-e Maršový,…</snippet>",
  ]);
});

test("a limit keeps the best hits", async () => {
  assert.deepEqual(await entries("hvězda", "map { 'limit': 3 }"), ["4", "12", "3"]);
});

test("the other unit path of the index is searched on its own", async () => {
  const hits = (await db.queryJson(
    `ft:search(${EXAMPLES}, 'hvězdy') ! serialize(ft:snippet(., 'hvězdy', map { 'width': 50 }))`,
  )) as string[];
  assert.equal(hits.length, 35);
  assert.ok(hits.every((s) => s.includes("<mark>hvězdy</mark>")), hits.join("\n"));
  assert.ok(hits.includes("<snippet>(<mark>hvězdy</mark> doutnaly slabě)</snippet>"));
});

test("EXPLAIN shows the index", async () => {
  const plan = await db.explain(`ft:search(${ENTRIES}, 'hvězda', map { 'limit': 3 })`);
  assert.match(plan, /^FullTextScan #0 fulltext-index entries \/\/entry$/m);
  assert.match(plan, /^ {2}Limit 3$/m);
});

test("without the index, the same entries are found by reading them", async () => {
  const queries = ["hvězda", '"nebe a země"', "hvězd* NOT slunce", "měsíc OR slunce"];
  const indexed = await Promise.all(queries.map((q) => entries(q)));
  await db.dropFullTextIndex("dict", "haller", "entries");
  await assert.rejects(
    db.dropFullTextIndex("dict", "haller", "entries"),
    (e: unknown) => e instanceof UrdrError && e.code === "urdr:RES0001",
  );
  assert.doesNotMatch(await db.explain(`ft:search(${ENTRIES}, 'hvězda')`), /FullTextScan/);
  for (const [i, q] of queries.entries()) {
    // Scores rank among the searched nodes now, so only the set must match.
    assert.deepEqual((await entries(q)).sort(), [...indexed[i]!].sort(), q);
  }
});

test("an index with lemmas answers searches by lemma", async () => {
  await db.createFullTextIndex("dict", "haller", "lemmas", {
    units: ["//entry", "//example"],
    language: "cs",
    lemmas: true,
  });
  const listed = await db.listIndexes("dict", "haller");
  assert.equal(listed[0]!.fullText[0]!.lemmas, true);
  const byLemma = "map { 'lemma': true() }";
  assert.match(
    await db.explain(`ft:search(${ENTRIES}, 'nebe', ${byLemma})`),
    /^FullTextScan #0 fulltext-index lemmas \/\/entry$/m,
  );
  const words = (await db.queryJson(
    `distinct-values(ft:search(${EXAMPLES}, 'nebe', ${byLemma}) ! tokenize(lower-case(.), '\\W+'))`,
  )) as string[];
  for (const w of ["nebe", "nebi", "nebes"]) assert.ok(words.includes(w), w);
  // Searched directly in Czech, the same entries are found (ranked among
  // the entries only, so compared as sets).
  const direct = (await db.queryJson(
    `let $u := (${ENTRIES})[true()] return ft:search($u, 'nebe', map { 'lemma': true(), 'language': 'cs' }) ! string(@num)`,
  )) as string[];
  assert.deepEqual((await entries("nebe", byLemma)).sort(), [...direct].sort());
  assert.ok(direct.length > (await entries("nebe")).length);
});
