// SCRAM client against the RFC 7677 example exchange.
import { test } from "node:test";
import assert from "node:assert/strict";
import { ScramClient, ScramError, deriveCredential, scramCredential } from "../src/scram.js";

const enc = new TextEncoder();
const dec = new TextDecoder();

const SERVER_FIRST = "r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,s=W22ZaJ0SNY7soEsUEjb6gQ==,i=4096";

test("RFC 7677 example", async () => {
  const c = new ScramClient("user", "pencil", undefined, "rOprNGfwEbeRWgbNEkqO");
  assert.equal(c.mechanism, "SCRAM-SHA-256");
  assert.equal(dec.decode(c.clientFirst()), "n,,n=user,r=rOprNGfwEbeRWgbNEkqO");
  const final = await c.clientFinal(enc.encode(SERVER_FIRST));
  assert.equal(
    dec.decode(final),
    "c=biws,r=rOprNGfwEbeRWgbNEkqO%hvYDpWUa2RaTCAfuxFIlj)hNlF$k0,p=dHzbZapWIk4jUhN+Ute9ytag9zjfMHgsqmmiz7AndVQ=",
  );
  c.verifyServerFinal(enc.encode("v=6rriTRBi23WpRR/wtup+mMhUZUn/dB5nLTJRsjl95G4="));
});

test("a wrong server signature is rejected", async () => {
  const c = new ScramClient("user", "pencil", undefined, "rOprNGfwEbeRWgbNEkqO");
  await c.clientFinal(enc.encode(SERVER_FIRST));
  assert.throws(() => c.verifyServerFinal(enc.encode("v=AAAA")), ScramError);
  assert.throws(() => c.verifyServerFinal(enc.encode("e=invalid-proof")), ScramError);
});

test("channel binding uses SCRAM-SHA-256-PLUS", async () => {
  const c = new ScramClient("a,b=c", "pw", new Uint8Array(32).fill(7), "abc");
  assert.equal(c.mechanism, "SCRAM-SHA-256-PLUS");
  assert.equal(dec.decode(c.clientFirst()), "p=tls-exporter,,n=a=2Cb=3Dc,r=abc");
  const final = dec.decode(await c.clientFinal(enc.encode("r=abcXYZ,s=AAAA,i=4096")));
  const binding = Buffer.from(final.split(",")[0]!.slice(2), "base64");
  assert.equal(binding.subarray(0, 16).toString(), "p=tls-exporter,,");
  assert.deepEqual([...binding.subarray(16)], Array(32).fill(7));
});

test("a client that could bind says so when the server did not offer it", async () => {
  const c = new ScramClient("user", "pencil", new Uint8Array(32).fill(7), "abc", false);
  assert.equal(c.mechanism, "SCRAM-SHA-256");
  assert.equal(dec.decode(c.clientFirst()), "y,,n=user,r=abc");
  const final = dec.decode(await c.clientFinal(enc.encode("r=abcXYZ,s=AAAA,i=4096")));
  assert.equal(Buffer.from(final.split(",")[0]!.slice(2), "base64").toString(), "y,,");
});

test("a server nonce that does not extend ours is rejected", async () => {
  const c = new ScramClient("user", "pencil", undefined, "abc");
  await assert.rejects(c.clientFinal(enc.encode("r=xyz,s=AAAA,i=4096")), ScramError);
  await assert.rejects(c.clientFinal(enc.encode("r=abc,s=AAAA,i=4096")), ScramError);
  await assert.rejects(c.clientFinal(enc.encode("r=abcd,s=AAAA,i=1")), ScramError);
});

test("a derived credential matches the RFC 7677 keys", async () => {
  // The same salt and password as the RFC example; the Rust server's
  // ScramCredential::derive gives these bytes too.
  const salt = Uint8Array.from(atob("W22ZaJ0SNY7soEsUEjb6gQ=="), (ch) => ch.charCodeAt(0));
  const c = await deriveCredential("pencil", salt, 4096);
  const b64 = (b: Uint8Array) => btoa(String.fromCharCode(...b));
  assert.equal(b64(c.storedKey), "WG5d8oPm3OtcPnkdi4Uo7BkeZkBFzpcXkuLmtbsT4qY=");
  assert.equal(b64(c.serverKey), "wfPLwcE6nTWhTAmQ7tl2KeoiWGPlZqQxSrmfPwDl2dU=");
});

test("new credentials get a fresh salt and refuse short passwords", async () => {
  const a = await scramCredential("long enough");
  const b = await scramCredential("long enough");
  assert.equal(a.salt.length, 16);
  assert.notDeepEqual(a.salt, b.salt);
  await assert.rejects(scramCredential("short"), RangeError);
});
