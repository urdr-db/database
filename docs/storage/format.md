# On-disk format, version 1

This file describes the page format that `urdr-storage-api` defines. Every
storage backend that writes pages (the page store in `urdr-storage-page`, and
the in-memory backend for tests) uses it. Changing anything here needs a
format version bump or a feature flag, an upgrade path and a compatibility
test (ARCHITECTURE.md invariant 3), and the maintainer's review.

All multi-byte fields are little-endian on every platform.

The version here is the page format's. What the records inside the pages
mean (nodes, catalog, indexes) is versioned separately, by the data-format
version each database records in its `urdr.format` tree (decision
`format-upgrade`). A change to either raises its version and adds an
upgrade step that `urdr upgrade` runs; a change of the page format also
needs a step that can still read the old pages.

## Pages

- Page size: 8192 bytes. Format version 1 accepts no other size. The size is
  recorded in the file header so a later version can allow others.
- Page buffers in memory are aligned to 4096 bytes so direct I/O works.
- Pages are numbered by 64-bit page IDs. Page 0 is the file header.

### Page header

Every page starts with this 32-byte header.

| Offset | Size | Field | Notes |
| --- | --- | --- | --- |
| 0 | 4 | checksum | Of bytes 4 to the end of the page |
| 4 | 2 | format major version | 1 |
| 6 | 1 | page type | See below |
| 7 | 1 | flags | Must be zero in version 1 |
| 8 | 8 | page ID | The page's own number; catches misdirected writes |
| 16 | 8 | page LSN | WAL position of the last change; makes redo idempotent |
| 24 | 8 | reserved | Must be zero in version 1 |

A backend verifies every page it reads, in this order: checksum, format
version, page ID, flags and reserved bytes, page type. A page that fails any
check is returned as an error, never as data (invariant 2). Checking the
checksum first means a torn or corrupted page is reported as a checksum
mismatch before any of its fields is trusted.

### Page types

| Value | Type |
| --- | --- |
| 0 | invalid (a zeroed page) |
| 1 | file header |
| 2 | free page |
| 3 | free-space map |
| 4 | B+tree inner page |
| 5 | B+tree leaf page |
| 6 | overflow page |
| 7 | undo page (needs feature `INCOMPAT_MVCC_UNDO`) |
| 8 | transaction status page (needs feature `INCOMPAT_MVCC_UNDO`) |

A new page type needs a feature flag, so builds that do not know it refuse
the file.

### Checksums

The checksum algorithm is CRC-32C (Castagnoli). It is hardware-accelerated on
x86-64 (SSE4.2) and ARMv8, including Apple Silicon, and detects every
single-bit error and every burst error up to 32 bits. The file header records
the algorithm id (1 = CRC-32C) so a later version can add others. Page 0 is
always checksummed with CRC-32C so it can be verified before the file's
settings are known.

## File header (page 0)

The payload of page 0, at offsets from the end of the page header:

| Offset | Size | Field |
| --- | --- | --- |
| 0 | 8 | magic `URDRDB\r\n` |
| 8 | 2 | format major version |
| 10 | 2 | reserved, zero |
| 12 | 4 | page size in bytes |
| 16 | 1 | checksum algorithm id |
| 17 | 7 | reserved, zero |
| 24 | 8 | compatible feature bits |
| 32 | 8 | read-only-compatible feature bits |
| 40 | 8 | incompatible feature bits |
| 48 | 16 | database ID |
| 64 | rest | backend metadata, defined by the backend's format |

The magic contains `\r\n` so a file mangled by line-ending conversion is
rejected at once.

### Versioning and feature flags

The format major version changes only for layout changes older code cannot
read. Additive changes use feature flags, in the style of ext4:

- **Compatible:** code that does not know the feature may ignore it.
- **Read-only-compatible:** code that does not know the feature may open the
  file for reading only.
- **Incompatible:** code that does not know the feature must refuse to open
  the file.

Version 1 defines one feature:

| Kind | Bit | Name | Meaning |
| --- | --- | --- | --- |
| Incompatible | 0 | `INCOMPAT_MVCC_UNDO` | The file holds undo pages and transaction status pages written by `urdr-txn` (see `docs/storage/mvcc.md`). Databases created by `urdr-txn` always set it. |

## Backend contract

The `StorageBackend` trait is async. Its futures are written for the
single-threaded seeded executor in `urdr-sim` and for per-core executors in
production, so they need not be `Send`. Callers must never hold a page latch
across an `.await`.

A write is durable only after a later `sync` completes. Torn writes are
repaired by full-page images in the write-ahead log (P0-16), not by the
backend.

Every backend must pass the shared conformance suite in
`urdr-storage-mem` (feature `conformance`). A backend's test crate
implements `conformance::Harness` (create, clean reopen, corrupt a stored
page) and calls `backend_conformance_tests!` to get one test per case.
`MemBackend` in the same crate is the reference implementation.

## Decisions

These choices are proposed in P0-13 and wait for the maintainer's review:

| Decision | Choice | Main alternative |
| --- | --- | --- |
| Async model | Async storage stack on the `urdr-sim` executor | Sync API with a deterministic thread scheduler |
| Torn writes | Full-page images in the WAL | Doublewrite buffer, copy-on-write pages |
| Page size | 8 KiB, fixed in version 1 | 4 KiB, 16 KiB, per-database |
| Checksum | CRC-32C | XXH3-64 |
| Page header | 32 bytes with page ID and LSN | 8-byte minimal header |
| Page IDs | 64-bit | 32-bit |
| Versioning | Major version plus three feature bitsets | Single version number |
