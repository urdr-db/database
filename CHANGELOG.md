# Changelog

## Unreleased

- `urdr-storage-api`: on-disk format version 1 (8 KiB pages, 32-byte page header with CRC-32C checksum, page ID and LSN; file header with feature flags) and the async `StorageBackend` trait. See `docs/storage/format.md`.
- Workspace scaffold: layered crates, layer check, CI, architecture and agent guides, Phase 0 work packages.
