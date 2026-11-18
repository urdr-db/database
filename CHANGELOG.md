# Changelog

## Unreleased

- `urdr-sim`: deterministic simulation harness with a seeded single-threaded async executor, simulated clock, fault-injecting simulated disk (lost, torn and reordered writes, sync errors, full disk), deterministic sync primitives, and a seed runner that replays failures (P0-04).
- `urdr-xdm`: XDM core types (P0-07): items, immutable shared sequences, atomic values with all XPath 3.1 built-in atomic types, unbounded `Integer` and `Decimal`, date/time and duration values, node handles over a `TreeSource` trait, insertion-ordered maps with `op:same-key` keys, arrays, and a function item placeholder.
- `urdr-xq-syntax`: context-sensitive XPath/XQuery lexer (P0-09) with parser-driven modes, source spans, comments kept as trivia, and a stand-alone `tokenize` driver; every applicable QT3 query tokenizes. New `fuzz/` crate with a lexer fuzz target, run for 10 minutes in CI.
- `urdr-storage-api`: on-disk format version 1 (8 KiB pages, 32-byte page header with CRC-32C checksum, page ID and LSN; file header with feature flags) and the async `StorageBackend` trait. See `docs/storage/format.md`.
- Ratatoskr wire protocol 1.0 draft (P0-19): frame format, session, auth, query, result, cancel and error messages as a Protocol Buffers schema in `spec/protocol`, shared test vectors, a generated Rust codec in `urdr-protocol` and a generated TypeScript codec in `@urdr/client`.
- Workspace scaffold: layered crates, layer check, CI, architecture and agent guides, Phase 0 work packages.
