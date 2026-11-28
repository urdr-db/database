import assert from "node:assert/strict";
import { test } from "node:test";
import { backupFileParts, backupPieces } from "../src/backup.js";

test("a server cannot send a file outside the folder", () => {
  assert.deepEqual(backupFileParts("backup.json"), ["backup.json"]);
  assert.deepEqual(backupFileParts("database/a/b"), ["database", "a", "b"]);
  for (const bad of ["", "x", "database", "../x", "database/../../x", "/etc/passwd", "database/a\\..\\x", "database/c:x", "database//x", "database/a\u0000"]) {
    assert.equal(backupFileParts(bad), undefined, bad);
  }
});

test("files go in pieces and empty files in one", () => {
  assert.deepEqual(backupPieces(0, 4), [[0, 0]]);
  assert.deepEqual(backupPieces(9, 4), [[0, 4], [4, 4], [8, 1]]);
  assert.equal(backupPieces(8, 4).length, 2);
});
