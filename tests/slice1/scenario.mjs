// Phase 1, slice 1 (docs/work-packages/phase-1.md, decision 28): the
// TypeScript client against a live `urdr` server.
//
//   1. connect over TLS and authenticate;
//   2. create a database and a collection, store the Haller fixture;
//   3. run //lemma[. = 'všemír']/ancestor::entry/@num and get ["1"];
//   4. fetch the document back, the same document as the fixture
//      (architecture invariant 21);
//   5. kill and restart the server; steps 3 and 4 still pass.
//
// Run from the repository root after `cargo build -p urdr-server` and
// `npm --prefix clients/typescript run build`:
//
//   node --test tests/slice1/scenario.mjs
//
// URDR_BIN overrides the server binary. URDR_DOCKER_IMAGE runs the server
// from that Docker image instead (Linux only; P1-26): the data directory is
// mounted at /data and the container shares the host network.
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
const image = process.env.URDR_DOCKER_IMAGE;
let containers = 0;

/**
 * The command that runs `urdr args…` on `dataDir`: the binary itself, or
 * `docker run` of the image with `dataDir` as /data, as the current user so
 * the files stay readable by the test.
 */
function urdr(dataDir, args, name) {
  const at = (a) => (a === dataDir ? "/data" : a);
  if (!image) return { file: bin, args };
  const user = `${process.getuid()}:${process.getgid()}`;
  const run = ["run", "--rm", "--network", "host", "--user", user, "-v", `${dataDir}:/data`];
  if (name) run.push("--name", name);
  // Passed on only where set, as for `urdr init`.
  run.push("-e", "URDR_ADMIN_PASSWORD");
  return { file: "docker", args: [...run, image, ...args.map(at)] };
}

function serve(dataDir) {
  const name = image ? `urdr-slice1-${process.pid}-${++containers}` : undefined;
  const cmd = urdr(dataDir, ["serve", "--data-dir", dataDir, "--listen", "127.0.0.1:0"], name);
  const child = spawn(cmd.file, cmd.args, { stdio: ["ignore", "pipe", "inherit"] });
  child.container = name;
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
    // `docker kill` sends SIGKILL to the server inside the container.
    if (child.container) execFileSync("docker", ["kill", child.container], { stdio: "ignore" });
    else child.kill("SIGKILL");
  });
}

async function queryAndFetch(port, ca) {
  const db = await connect({ port, ca, username: "admin", password });
  try {
    assert.deepEqual(await db.queryJson(query, { context }), ["1"], "step 3: query result");
    const fetched = await db.retrieveDocument(context.database, context.path);
    assert.equal(
      sameMarkup(Buffer.from(fetched).toString("utf8")),
      sameMarkup(fixture.toString("utf8")),
      "step 4: document round trip",
    );
  } finally {
    db.close();
  }
}

test("slice 1 scenario", async () => {
  if (!image) assert.ok(existsSync(bin), `server binary not found at ${bin}`);
  const dataDir = mkdtempSync(join(tmpdir(), "urdr-slice1-"));
  try {
    const init = urdr(dataDir, ["init", "--data-dir", dataDir, "--self-signed"]);
    execFileSync(init.file, init.args, {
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

/**
 * The document with the whitespace a parser does not report made uniform:
 * inside start and end tags, between top-level nodes, and at the end. Two
 * documents with equal results are the same document in the sense of
 * architecture invariant 21; the server only promises that much.
 */
function sameMarkup(xml) {
  let out = "";
  let i = 0;
  let depth = 0;
  const skipTo = (end) => {
    const j = xml.indexOf(end, i);
    const stop = j < 0 ? xml.length : j + end.length;
    out += xml.slice(i, stop);
    i = stop;
  };
  while (i < xml.length) {
    if (xml.startsWith("<!--", i)) skipTo("-->");
    else if (xml.startsWith("<![CDATA[", i)) skipTo("]]>");
    else if (xml.startsWith("<?", i)) skipTo("?>");
    else if (xml.startsWith("<!", i)) skipTo(">");
    else if (xml[i] === "<") {
      // A tag: collapse whitespace outside attribute values.
      const end = xml[i + 1] === "/";
      let tag = "";
      let quote = "";
      for (i++; i < xml.length; i++) {
        const c = xml[i];
        if (quote) {
          tag += c;
          if (c === quote) quote = "";
        } else if (c === '"' || c === "'") {
          tag += c;
          quote = c;
        } else if (c === ">") {
          i++;
          break;
        } else if (/\s/.test(c)) {
          if (!tag.endsWith(" ")) tag += " ";
        } else tag += c;
      }
      tag = tag.replace(/ ?= ?/g, "=").replace(/ ?(\/?)$/, "$1");
      const empty = tag.endsWith("/");
      out += `<${tag}>`;
      depth += end ? -1 : empty ? 0 : 1;
    } else {
      const j = xml.indexOf("<", i);
      const stop = j < 0 ? xml.length : j;
      const text = xml.slice(i, stop);
      out += depth === 0 ? text.trim() : text;
      i = stop;
    }
  }
  return out;
}
