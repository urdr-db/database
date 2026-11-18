# Page store (`urdr-storage-page`)

`PageStore` is the on-disk `StorageBackend`: one data file per database,
made of 8 KiB pages in the format of `docs/storage/format.md`. All I/O goes
through `urdr-io`, so the same code runs on the real disk and on the
simulated disk.

## Decisions (P0-17)

| Question | Choice | Status |
| --- | --- | --- |
| How page changes are logged | A short redo note per change, plus a full page image the first time a page changes after a checkpoint | Proposed |
| How free pages are tracked | A bitmap page map, so pages can be placed near related pages | Proposed |
| How the page map survives a crash | Every allocate and free is logged in the WAL and replayed by recovery | Decided |
| How B+tree pages store keys | The shared prefix of a page's keys is stored once | Proposed |

Part 1 (this document so far) covers the file layout and the page map.
Logging the map, the B+tree page format and the crash suites follow.

## File layout

| Page | Contents |
| --- | --- |
| 0 | File header (`FileHeader`), written once when the file is created |
| 1 | Page map of group 0 |
| `g × 32,576` for g ≥ 1 | Page map of group g |
| everything else | Data pages handed out by `allocate_page` |

## Page map

Pages are split into groups of 32,576 pages (about 255 MiB). Each group
has one map page that stores two bits per page:

| Bits | State |
| --- | --- |
| 00 | Free: never allocated, or freed |
| 01 | Allocated, not written since |
| 10 | Written |
| 11 | Reserved: the file header or a map page |

Two bits instead of one let the store answer `PageNotWritten` for a page
that was allocated but not yet written, also after a reopen, so a reused
page never shows its old contents.

The map page's payload starts with a 16-byte group header holding the
group's high-water mark: one past the highest page of the group ever
handed out. Page 0 counts towards it; map pages do not, because callers
never get them. `page_count` is the high-water mark of the last group.
A group's successor exists once the group is full.

## Allocation

`allocate_page` hands out the lowest free page, so freed space is reused
before the file grows, and the result is deterministic. Each group keeps an
in-memory hint below which it has no free page, so allocation does not
rescan full groups. When no page is free, the high-water mark moves up by
one, skipping map pages.

## File growth

The file grows when a page beyond its end is written, by at least 1 MiB
and by one eighth of its size, up to 64 MiB at a time. Growing in steps
keeps the file in few extents and makes `set_len` rare.

## Durability

`write_page` writes the page at once. `sync` writes the changed map pages
and then syncs the file. Until the WAL integration lands (part 2), a crash
between syncs can leave the map behind the pages; the store is not yet
crash-safe on its own.

## Tests

- `tests/conformance.rs` runs the shared backend conformance suite on the
  simulated disk and on the real file system.
- `tests/store.rs` covers allocation across groups, map pages, file growth,
  and opening damaged or foreign files.
