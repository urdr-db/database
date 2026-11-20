// Phase 1, slice 1 (decision 28) over the HTTP API (P1-23, decision 75):
// the same five steps as scenario.mjs, with plain HTTPS requests to
// /v1 instead of the TypeScript client.
//
// Run from the repository root after `cargo build -p urdr-server`:
//
//   node --test tests/slice1/http.mjs
//
// URDR_BIN overrides the server binary.
import { test } from "node:test";
import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { existsSync, mkdtempSync, readFileSync, rmSync } from "node:fs";
import { request } from "node:https";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const repo = fileURLToPath(new URL("../../", import.meta.url));
const bin = process.env.URDR_BIN ?? join(repo, "target", "debug", process.platform === "win32" ? "urdr.exe" : "urdr");
const fixture = readFileSync(join(repo, "testdata", "fixtures", "haller1_0001-0017.xml"));
const password = "slice one password";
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

/** One HTTPS request; resolves to { status, type, body } with body a Buffer. */
function call(port, ca, auth, method, path, { body, headers = {} } = {}) {
  return new Promise((resolve, reject) => {
    const req = request(
      { host: "127.0.0.1", servername: "localhost", port, ca, method, path, headers: { authorization: auth, ...headers } },
      (res) => {
        const parts = [];
        res.on("data", (c) => parts.push(c));
        res.on("end", () =>
          resolve({ status: res.statusCode, type: res.headers["content-type"] ?? "", body: Buffer.concat(parts) }),
        );
      },
    );
    req.on("error", reject);
    req.end(body);
  });
}

const doc = "/v1/databases/dict/documents/haller/haller1_0001-0017.xml";

async function queryAndFetch(port, ca, auth) {
  const r = await call(port, ca, auth, "POST", "/v1/query", {
    headers: { "content-type": "application/json", accept: "application/json" },
    body: JSON.stringify({ query, context: { database: "dict", path: "haller/haller1_0001-0017.xml" } }),
  });
  assert.equal(r.status, 200, r.body.toString());
  assert.deepEqual(JSON.parse(r.body.toString()), ["1"], "step 3: query result");
  const fetched = await call(port, ca, auth, "GET", doc);
  assert.equal(fetched.status, 200);
  assert.match(fetched.type, /^application\/xml/);
  assert.equal(sameMarkup(fetched.body.toString("utf8")), sameMarkup(fixture.toString("utf8")), "step 4: document round trip");
}

test("slice 1 scenario over HTTP", async () => {
  assert.ok(existsSync(bin), `server binary not found at ${bin}`);
  const dataDir = mkdtempSync(join(tmpdir(), "urdr-slice1-http-"));
  try {
    execFileSync(bin, ["init", "--data-dir", dataDir, "--self-signed"], {
      env: { ...process.env, URDR_ADMIN_PASSWORD: password },
      stdio: "pipe",
    });
    const ca = readFileSync(join(dataDir, "tls", "server.crt"), "utf8");
    const basic = `Basic ${Buffer.from(`admin:${password}`).toString("base64")}`;

    let server = await serve(dataDir);
    try {
      // Step 1: log in, and trade the password for a token.
      const denied = await call(server.port, ca, "Basic eDp5", "GET", "/v1/databases");
      assert.equal(denied.status, 401);
      const t = await call(server.port, ca, basic, "POST", "/v1/tokens");
      assert.equal(t.status, 201);
      const bearer = `Bearer ${JSON.parse(t.body.toString()).token}`;
      // Step 2.
      for (const path of ["/v1/databases/dict", "/v1/databases/dict/collections/haller"]) {
        assert.equal((await call(server.port, ca, bearer, "PUT", path)).status, 201, path);
      }
      const stored = await call(server.port, ca, bearer, "PUT", `${doc}?mode=create`, {
        headers: { "content-type": "application/xml" },
        body: fixture,
      });
      assert.equal(stored.status, 204, stored.body.toString());
      // Steps 3 and 4.
      await queryAndFetch(server.port, ca, bearer);
    } finally {
      await kill(server.child);
    }

    // Step 5: tokens end with the server; the password still works.
    server = await serve(dataDir);
    try {
      await queryAndFetch(server.port, ca, basic);
    } finally {
      await kill(server.child);
    }
  } finally {
    rmSync(dataDir, { recursive: true, force: true });
  }
});

/** As in scenario.mjs: whitespace a parser does not report made uniform. */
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
