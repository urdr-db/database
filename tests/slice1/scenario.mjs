// Phase 1, slice 1 (docs/work-packages/phase-1.md, decision 28): the
// TypeScript client against a live `urdr` server.
//
//   1. connect over TLS and authenticate;
//   2. create a database and a collection, store the Haller fixture;
//   3. run //lemma[. = 'všemír']/ancestor::entry/@num and get ["1"];
//   4. fetch the document back, identical to the fixture;
//   5. kill and restart the server; steps 3 and 4 still pass.
//
// Run from the repository root after `cargo build -p urdr-server` and
// `npm --prefix clients/typescript run build`:
//
//   node --test tests/slice1/scenario.mjs
//
// URDR_BIN overrides the server binary.
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";
import { connect } from "../../clients/typescript/dist/index.js";

const repo = fileURLToPath(new URL("../../", import.meta.url));
const bin = process.env.URDR_BIN ?? join(repo, "target", "debug", process.platform === "win32" ? "urdr.exe" : "urdr");
const fixture = readFileSync(join(repo, "testdata", "fixtures", "haller1_0001-0017.xml"));
const password = "slice one password";
const context = { database: "dict", path: "haller/haller1_0001-0017.xml" };
const query = "//lemma[. = 'všemír']/ancestor::entry/@num";

function serve(dataDir) {
  const child = spawn(bin, ["serve", "--data-dir", dataDir, "--listen", "127.0.0.1:0"], {
    stdio: ["ignore", "pipe", "inherit"],
  });
  return new Promise((resolve, reject) => {
    let out = "";
    child.stdout.on("data", (b) => {
      out += b.toString();
      const m = /listening on [^\s]*:(\d+)/.exec(out);
      if (m) resolve({ child, port: Number(m[1]) });
    });
    child.once("exit", (code) => reject(new Error(`urdr exited with ${code}`)));
  });
}

function kill(child) {
  return new Promise((resolve) => {
    if (child.exitCode !== null) return resolve();
    child.once("exit", () => resolve());
    child.kill("SIGKILL");
  });
}

async function queryAndFetch(port, ca) {
  const db = await connect({ port, ca, username: "admin", password });
  try {
    assert.deepEqual(await db.queryJson(query, { context }), ["1"], "step 3: query result");
    const fetched = await db.retrieveDocument(context.database, context.path);
    assert.ok(Buffer.from(fetched).equals(fixture), "step 4: document round trip");
  } finally {
    db.close();
  }
}

test("slice 1 scenario", async () => {
  assert.ok(existsSync(bin), `server binary not found at ${bin}`);
  const dataDir = mkdtempSync(join(tmpdir(), "urdr-slice1-"));
  try {
    execFileSync(bin, ["init", "--data-dir", dataDir, "--self-signed"], {
      env: { ...process.env, URDR_ADMIN_PASSWORD: password },
      stdio: "pipe",
    });
    const ca = readFileSync(join(dataDir, "tls", "server.crt"), "utf8");

    let server = await serve(dataDir);
    try {
      // Steps 1 and 2.
      const db = await connect({ port: server.port, ca, username: "admin", password });
      await db.createDatabase(context.database);
      await db.createCollection(context.database, "haller");
      await db.storeDocument(context.database, context.path, fixture, { mode: "create" });
      db.close();
      // Steps 3 and 4.
      await queryAndFetch(server.port, ca);
    } finally {
      await kill(server.child);
    }

    // Step 5.
    server = await serve(dataDir);
    try {
      await queryAndFetch(server.port, ca);
    } finally {
      await kill(server.child);
    }
  } finally {
    rmSync(dataDir, { recursive: true, force: true });
  }
});
