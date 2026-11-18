# Changelog

## Unreleased

- `urdr-storage-mem`: in-memory `StorageBackend` and the shared backend conformance suite (`conformance` feature, `backend_conformance_tests!`), reused by the page store.
- `urdr-storage-api`: on-disk format version 1 (8 KiB pages, 32-byte page header with CRC-32C checksum, page ID and LSN; file header with feature flags) and the async `StorageBackend` trait. See `docs/storage/format.md`.
- Ratatoskr wire protocol 1.0 draft (P0-19): frame format, session, auth, query, result, cancel and error messages as a Protocol Buffers schema in `spec/protocol`, shared test vectors, a generated Rust codec in `urdr-protocol` and a generated TypeScript codec in `@urdr/client`.
- Workspace scaffold: layered crates, layer check, CI, architecture and agent guides, Phase 0 work packages.
