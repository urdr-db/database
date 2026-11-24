// The browser entry point loads no Node.js module, and WebSocket URLs.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { connectWebSocket, websocketUrl } from "../src/browser.js";

test("the browser entry imports no Node.js module", () => {
  const seen = new Set<string>();
  const visit = (url: URL) => {
    if (seen.has(url.href)) return;
    seen.add(url.href);
    const source = readFileSync(fileURLToPath(url), "utf8");
    for (const [, spec] of source.matchAll(/(?:from|import)\s*["']([^"']+)["']/g)) {
      assert.ok(!spec!.startsWith("node:"), `${url.pathname} imports ${spec}`);
      if (spec!.startsWith(".")) visit(new URL(spec!, url));
    }
  };
  visit(new URL("../src/browser.js", import.meta.url));
  assert.ok(seen.size > 3);
});

test("WebSocket URLs get the endpoint path", () => {
  assert.equal(websocketUrl("wss://db.example.org:7878").href, "wss://db.example.org:7878/ratatoskr");
  assert.equal(websocketUrl("wss://db.example.org/proxy/urdr").href, "wss://db.example.org/proxy/urdr");
  assert.throws(() => websocketUrl("https://db.example.org"));
});

test("openSocket opens the socket in place of WebSocket", async () => {
  let asked: [string, string] | undefined;
  const fake = {
    binaryType: "blob",
    protocol: "",
    url: "",
    onopen: null as null | (() => void),
    onerror: null as null | (() => void),
    onclose: null as null | ((e: { code: number }) => void),
    close() {},
  };
  const opened = connectWebSocket({
    url: "wss://db.example.org:7878",
    username: "u",
    password: "p",
    openSocket: (url, protocol) => {
      asked = [url.href, protocol];
      fake.url = url.href;
      // A server that answers with another subprotocol is refused.
      fake.protocol = "other";
      queueMicrotask(() => fake.onopen?.());
      return fake as unknown as WebSocket;
    },
  });
  await assert.rejects(opened, /subprotocol "other"/);
  assert.deepEqual(asked, ["wss://db.example.org:7878/ratatoskr", "ratatoskr.v1"]);
  assert.equal(fake.binaryType, "arraybuffer");
});
