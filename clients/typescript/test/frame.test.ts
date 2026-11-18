import { test } from "node:test";
import assert from "node:assert/strict";
import {
  DEFAULT_MAX_FRAME_SIZE,
  HANDSHAKE_MAX_FRAME_SIZE,
  ProtocolError,
  decodeFrame,
  encodeFrame,
  frame,
  v1,
} from "../src/frame.js";

const code = (c: string) => (e: unknown) => e instanceof ProtocolError && e.code === c;

test("partial frames need more bytes", () => {
  const bytes = encodeFrame(frame(v1.FrameType.RESULT_END, 7, { itemCount: 3n, elapsedMicros: 10n }));
  for (let cut = 0; cut < bytes.length; cut++) {
    assert.equal(decodeFrame(bytes.subarray(0, cut)), undefined);
  }
  const extra = new Uint8Array([...bytes, 0xde, 0xad]);
  const decoded = decodeFrame(extra);
  assert.ok(decoded);
  assert.equal(decoded.used, bytes.length);
  assert.equal(decoded.frame.requestId, 7);
});

test("decodes at a non-zero byte offset", () => {
  const bytes = encodeFrame(frame(v1.FrameType.CANCEL, 9));
  const padded = new Uint8Array(bytes.length + 3);
  padded.set(bytes, 3);
  assert.equal(decodeFrame(padded.subarray(3))?.frame.requestId, 9);
});

test("rejects bad headers", () => {
  const d = (b: number[], max = DEFAULT_MAX_FRAME_SIZE) => () => decodeFrame(new Uint8Array(b), max);
  assert.throws(d([0, 0, 0, 5, 1, 0, 0, 0, 0]), code("PROT0002"));
  assert.throws(d([0, 0, 0, 6, 200, 0, 0, 0, 0, 0]), code("PROT0003"));
  assert.throws(d([0, 0, 0, 6, 0, 0, 0, 0, 0, 0]), code("PROT0003"));
  assert.throws(d([0, 0, 0, 6, 19, 1, 0, 0, 0, 0]), code("PROT0003"));
  assert.throws(d([0, 1, 0, 7], HANDSHAKE_MAX_FRAME_SIZE), code("PROT0004"));
  assert.throws(d([0, 0, 0, 8, 1, 0, 0, 0, 0, 0, 0x0a, 0x05]), code("PROT0002"));
});

test("refuses to encode oversized frames", () => {
  const f = frame(v1.FrameType.AUTH_CHALLENGE, 0, { data: new Uint8Array(100) });
  assert.throws(() => encodeFrame(f, 50), code("PROT0004"));
});
