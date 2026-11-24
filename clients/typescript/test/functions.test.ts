import { test } from "node:test";
import assert from "node:assert/strict";
import { BUILTIN_FUNCTIONS } from "../src/common.js";

const find = (prefix: string, name: string) => BUILTIN_FUNCTIONS.find((f) => f.prefix === prefix && f.name === name);

test("the catalog lists the server's built-in functions", () => {
  assert.ok(BUILTIN_FUNCTIONS.length > 100);
  assert.deepEqual(find("fn", "abs"), { prefix: "fn", name: "abs", arities: [1], since: "1.0" });
  // Variadic: only the counts below the open end are listed.
  assert.equal(find("fn", "concat")?.variadicFrom, 2);
  assert.ok(find("map", "get"));
  assert.equal(find("fn", "no-such-function"), undefined);
});
