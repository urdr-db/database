import { test } from "node:test";
import assert from "node:assert/strict";
import { variableName } from "../src/common.js";

test("a plain name has no namespace", () => {
  assert.deepEqual(variableName("word"), { namespaceUri: "", localName: "word" });
});

test("a Q{uri} name is split into namespace and local name", () => {
  assert.deepEqual(variableName("Q{urn:x}word"), { namespaceUri: "urn:x", localName: "word" });
  assert.deepEqual(variableName("Q{http://example.org/a}b"), { namespaceUri: "http://example.org/a", localName: "b" });
  assert.deepEqual(variableName("Q{}word"), { namespaceUri: "", localName: "word" });
});

test("a broken Q{uri} name is refused", () => {
  assert.throws(() => variableName("Q{urn:x"), RangeError);
  assert.throws(() => variableName("Q{urn:x}"), RangeError);
});
