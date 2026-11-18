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
| How the page map survives a crash | Every allocate and free is logged in the WAL and replayed by recovery | Decided by Martin |
| How B+tree pages store keys | The shared prefix of a page's keys is stored once | Proposed |

Parts 1 and 2 cover the file layout and the page map, including its crash
safety. The B+tree page format follows.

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

## Durability and crash safety

`write_page` writes the page at once. `sync` writes the changed map pages
and then syncs the file.

Without a write-ahead log (`PageStore::create` and `open`), the map is as of
the last `sync`. That is enough for tests and tools, not for a database.

With a log (`create_with_wal` and `open_with_wal`), the map is exact after
any crash:

1. **Every allocate and free is logged.** `allocate_page` appends a
   `PAGE_ALLOC` record and `free_page` a `PAGE_FREE` record (body: the page
   ID). The group's map page remembers the LSN of the last record applied to
   it, stored as the map page's page LSN.
2. **Map pages are logged as full images before they are written.** `sync`
   copies each changed map page and appends it as a `PAGE_IMAGE` record,
   while holding the map lock, so no allocate or free can fall between the
   copy and its image. It then flushes the log through the images
   (write-ahead) and only then overwrites the map pages. A map page torn by
   a crash during `sync` is repaired from its image.
3. **Recovery replays the log.** `open_with_wal` takes what `Wal::open`
   recovered. Each map page starts from the newer of its copy on disk and
   its latest image, and every logged allocate and free newer than that is
   applied in log order.

The log a database keeps must reach back to the last `sync`. The checkpoint
order is: note `redo = wal.end_lsn()`, `sync` the store, `wal.checkpoint(redo)`,
then `wal.truncate_before(redo)`.

Whether a page has been *written* is not logged. After a crash, a page
written since the last `sync` may read as `PageNotWritten` or fail its
checksum; redo restores its contents from the log. A page whose file
extension a crash undid reads as zeros and fails its checksum the same way.

## Tests

- `tests/conformance.rs` runs the shared backend conformance suite on the
  simulated disk and on the real file system.
- `tests/store.rs` covers allocation across groups, map pages, file growth,
  and opening damaged or foreign files.
- `tests/crash.rs` crashes a worker that allocates, writes, frees, flushes
  and checkpoints, at random moments on the simulated disk, three times
  per seed. After each recovery the allocated pages must equal the state
  after some prefix of the operations that includes every acknowledged
  one, and no page may read back data it never held. A second sweep also
  fails 2% of syncs. Plain `cargo test` runs 500 seeds; the nightly
  simulation workflow runs 10,000 per platform.
