# Schema format for message bodies

Status: **decided** on 18 Nov 2026 by the maintainer: option 1, Protocol Buffers (P0-19).

The frame header (§2 of `README.md`) is fixed in every option. Only the description and encoding of message bodies differ. Nearly all bytes on the wire are serialized XML or JSON results, which every option carries as opaque bytes, so the choice is mainly about tooling and schema evolution, not speed.

## Options

### 1. Protocol Buffers (recommended)

Rust: `prost` with `protox`, a pure-Rust schema compiler, so no `protoc` binary is needed on any CI platform, plus `pbjson` for the JSON mapping. TypeScript: `@bufbuild/protobuf` with `protoc-gen-es`. All Apache-2.0 or MIT.

- Decoders skip unknown fields by design, which matches the "additive only within a major version" rule.
- Mature generators in both languages; third parties can implement a client from the `.proto` alone.
- A standard JSON mapping makes test vectors readable.
- Pitfalls: no zero-copy decoding (each result chunk is copied once). No u8/u16 types. Byte-exact output across implementations needs the encoding rules in `README.md` §6. Two generator toolchains to keep pinned.

### 2. Custom IDL with our own generator

- Full control over the encoding, and no third-party codegen.
- Pitfalls: we design and maintain the encoding, its evolution rules and two generators. Every generator bug is a protocol bug. Outside implementers get no tools.

### 3. CBOR with a CDDL schema (RFC 8949, RFC 8610)

- Self-describing on the wire and an IETF standard; could carry XDM maps and arrays natively.
- Pitfalls: CDDL code generation for Rust and TypeScript is immature, so codecs would be hand-written and kept in line with the schema only by tests. Messages are larger unless integer keys are used.

### 4. FlatBuffers or Cap'n Proto

- Zero-copy reads.
- Pitfalls: Cap'n Proto's TypeScript support is weak. FlatBuffers has an awkward builder-style TypeScript API, append-only evolution and larger messages. Zero-copy buys little when payloads are opaque bytes.

## Decision

Protocol Buffers, chosen by the maintainer on 18 Nov 2026 (decision 18 in `docs/decisions.md`).
