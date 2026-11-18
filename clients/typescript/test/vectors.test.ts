// Round-trips every message in the shared test vectors
// (spec/protocol/test-vectors/v1.json). The Rust codec runs the same vectors,
// so both must agree byte for byte.
import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { equals, fromJson, toJson } from "@bufbuild/protobuf";
import type { JsonValue } from "@bufbuild/protobuf";
import { MESSAGE_SCHEMAS, decodeFrame, encodeFrame, v1, type Frame, type MessageFrameType } from "../src/frame.js";

interface Vector {
  name: string;
  requestId: number;
  type: string;
  message: JsonValue;
  frame: string;
}

const vectorsUrl = new URL("../../../../spec/protocol/test-vectors/v1.json", import.meta.url);
const doc = JSON.parse(readFileSync(fileURLToPath(vectorsUrl), "utf8")) as { vectors: Vector[] };

const toHex = (b: Uint8Array) => Buffer.from(b).toString("hex");

function frameType(name: string): MessageFrameType {
  const value = (v1.FrameType as unknown as Record<string, number>)[name.replace(/^FRAME_TYPE_/, "")];
  assert.ok(value !== undefined && value in MESSAGE_SCHEMAS, `unknown frame type ${name}`);
  return value as MessageFrameType;
}

for (const vec of doc.vectors) {
  test(vec.name, () => {
    const type = frameType(vec.type);
    const schema = MESSAGE_SCHEMAS[type];
    const message = fromJson(schema, vec.message);
    const expected = Buffer.from(vec.frame, "hex");

    const encoded = encodeFrame({ type, flags: 0, requestId: vec.requestId, message } as Frame);
    assert.equal(toHex(encoded), vec.frame, "encoding differs");

    const decoded = decodeFrame(new Uint8Array(expected));
    assert.ok(decoded, "whole frame");
    assert.equal(decoded.used, expected.length);
    assert.equal(decoded.frame.type, type);
    assert.equal(decoded.frame.requestId, vec.requestId);
    assert.ok(equals(schema, decoded.frame.message as never, message as never), "decoded message differs");

    // JSON mapping round-trips too.
    const json = toJson(schema, decoded.frame.message as never);
    assert.ok(equals(schema, fromJson(schema, json) as never, message as never), "JSON round trip");
  });
}

test("every frame type has a vector", () => {
  const seen = new Set(doc.vectors.map((v) => frameType(v.type)));
  for (const t of Object.keys(MESSAGE_SCHEMAS)) {
    assert.ok(seen.has(Number(t) as MessageFrameType), `no vector for frame type ${t}`);
  }
});
