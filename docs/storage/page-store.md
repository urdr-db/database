# Page store (`urdr-storage-page`)

`PageStore` is the on-disk `StorageBackend`: one data file per database,
made of 8 KiB pages in the format of `docs/storage/format.md`. All I/O goes
through `urdr-io`, so the same code runs on the real disk and on the
simulated disk.

## Decisions (P0-17)

| Question | Choice | Status |
| --- | --- | --- |
| How page changes are logged | A short redo note per change, plus a full page image the first time a page changes after a checkpoint | Decided by Martin |
| How free pages are tracked | A bitmap page map, so pages can be placed near related pages | Decided by Martin |
| How the page map survives a crash | Every allocate and free is logged in the WAL and replayed by recovery | Decided by Martin |
| How B+tree pages store keys | The shared prefix of a page's keys is stored once | Decided by Martin |

Parts 1 and 2 cover the file layout and the page map, including its crash
safety. Part 3 adds the B+tree node page format. The tree itself (search,
splits, deletes and their redo records) is built on the buffer manager; see
`docs/storage/btree.md`.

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

Only one change of the file's length is in flight at a time; a write that
needs the file longer waits for the change before it, and then grows the
file only if that change did not already. Writes run concurrently (a
checkpoint keeps several in flight, beside other work), and two `set_len` calls in flight
could land in either order: a shorter one landing last would cut off the
pages the other write had just put past it, which then read back as
zeros and fail their checksum.

`PageStore::trim` gives that room back: it shortens the file to the pages
below the high-water mark, which have never been written beyond. Compaction
calls it on the finished copy, so a compacted database holds no room
reserved ahead (in the 10 MB test dictionary that room was a tenth of the
data file). A crash during the trim leaves the file at either length, and
both open.

## Durability and crash safety

`write_page` writes the page at once. `write_pages` writes a run of up to
32 neighbouring pages (256 KiB) in one write, after checking that every one
of them is allocated; a crash before the next `sync` may tear the run at
any page, as it may lose any single write. `sync` writes the changed map
pages and then syncs the file.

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

## B+tree node pages

`node.rs` defines the layout of B+tree pages (page types 4, inner, and 5,
leaf): a slotted page whose entries are sorted by key.

**Fence keys and the shared prefix.** Each node covers the keys
`lower < key <= upper`; its two *fence keys* are stored on the page (empty
means unbounded). Every key between two fences starts with the fences'
common prefix, so that prefix is stored once and each entry keeps only the
rest of its key. Node IDs such as `1.3.7.2` and `1.3.7.3` share long
prefixes, so most of each key disappears. The fences also let a reader
check that it landed on the right page.

**Layout.** The payload starts with a 32-byte node header (slot count, heap
start, dead bytes, prefix length, level, link, and the offsets of the two
fences). Then come 12-byte slots in key order, then free space, then the
heap, which grows down from the end of the page and holds the fences, key
suffixes and values. A slot records where its entry lives and the first
four bytes of its key suffix, big-endian, so a binary search compares
plain integers and reads the heap only on a tie.

**Leaves and inner pages.** A leaf's value is the stored data and its link
is the right sibling, for range scans. An inner page's value is the 8-byte
ID of the child that holds keys up to the slot's key; the link is the child
for keys above the last slot.

**Checking.** `NodeRef::from_bytes` and `Node::open_bytes` check a page
before they hand out a view of it: the slots must not run into the heap,
and both fences and every entry must lie inside the heap. The check reads
every slot. Whoever keeps pages in memory needs it once per version of a
page's bytes and then views the page with `NodeRef::from_checked_bytes` or
`Node::open_checked_bytes`, which check nothing (decision
`page-check-once`; the buffer manager keeps the mark, see
`buffer-manager.md`). A read-only view never reads outside the page and
never panics on any bytes: an offset that points outside gives an empty
key or value. Changing a page relies on the check.

**Limits.** A key plus value may take at most `MAX_ENTRY` bytes (1,004), so
any page holds at least four entries next to two long fences; larger
values go to overflow pages.

**Splitting.** `split` moves the upper entries to a new page and returns
the separator key for the parent. For leaves the separator is shortened to
the shortest key between the two halves (suffix truncation), so inner pages
hold short keys and the tree stays shallow.

**Deletion** leaves dead space in the heap, which `compact` reclaims when
an insert needs contiguous room.

## Tests

- `tests/conformance.rs` runs the shared backend conformance suite on the
  simulated disk and on the real file system.
- `tests/store.rs` covers allocation across groups, map pages, file growth,
  writes that grow the file at once on a disk with random latency, runs of
  pages, and opening damaged or foreign files.
- `node.rs` unit and property tests: random inserts and removes, with and
  without a shared prefix, match a sorted map, survive compaction, and a
  split leaves every key on the correct side of the separator.
- `tests/crash.rs` crashes a worker that allocates, writes, frees, flushes
  and checkpoints, at random moments on the simulated disk, three times
  per seed. After each recovery the allocated pages must equal the state
  after some prefix of the operations that includes every acknowledged
  one, and no page may read back data it never held. A second sweep also
  fails 2% of syncs. Plain `cargo test` runs 500 seeds; the nightly
  simulation workflow runs 10,000 on Linux, and the release workflow runs
  10,000 on Linux, macOS and Windows.
