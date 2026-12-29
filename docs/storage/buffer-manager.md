# Buffer manager (`urdr-bufmgr`)

The buffer manager keeps recently used pages of a `StorageBackend` in
memory, so most page accesses never touch the disk. It decides which pages
to keep, writes changed pages back, and makes sure a changed page reaches
the disk only after the log records that describe the change.

## Decisions (P0-18)

| Question | Choice | Status |
| --- | --- | --- |
| How a cached page is found | A reserved memory map with one slot per page ID (vmcache) | Decided by Martin |
| Which page is evicted | Clock (second chance) | Decided by Martin |
| How readers and writers share a page | Optimistic reads, locked writes | Decided by Martin |
| How often a page's contents are checked | Once per version of its bytes, remembered by a checked mark (decision `page-check-once`) | Decided by Martin |

## Finding a page: one slot per page ID

At start the manager reserves address space for `max_pages` pages: page
`n` always lives at `base + n × 8 KiB`. Reserving address space costs no
memory; the operating system backs a slot with memory only when it is
first written, and the manager hands that memory back when the page is
evicted (`madvise(MADV_DONTNEED)` on Unix, `MEM_DECOMMIT` on Windows).

So there is no lookup table from page ID to buffer: each page has an 8-byte
state word in an array indexed by page ID, and a cache hit is one load of
that word. The `unsafe` code is `vm.rs` and the two functions in
`manager.rs` that turn a slot into a byte slice.

## The state word

The top byte of a page's state word says what the page is doing; the low
55 bits are its version, and the bit between them is its *checked mark*
(see below).

| State | Meaning |
| --- | --- |
| Evicted | Not in memory |
| Loading | Being read from the backend; other tasks wait for it |
| Unlocked | In memory, nobody holds it |
| Marked | Unlocked, and not used since the clock hand last passed |
| Shared (1 to 249 readers) | Fixed for reading |
| Locked | Fixed for writing |

The version grows every time a writer releases the page and every time the
page is evicted. That is what makes optimistic reads work.

## Reading and writing

- `read(id, f)` runs `f` on the page without taking a latch. It reads the
  version before and after; if it changed, `f` runs again on the new
  contents. Most reads are this kind: no state change, no cache-line
  writes.
- `fix_shared(id)` takes a shared latch, for a reader that needs the page
  to stay put while it works.
- `fix_exclusive(id)` takes the exclusive latch. Changing bytes through it
  marks the page dirty; releasing it bumps the version.
- `allocate()` allocates a page in the backend and returns it locked and
  zeroed. `free(id)` drops the page from the cache without writing it back
  and frees it in the backend.

A task that follows an old pointer in a tree may load a page while another
task frees it, or gets its ID for a new page. Both `free` and `allocate`
wait for such a load to end. `allocate` then drops what was loaded: the
old page, which can still come from the disk when a write of it was under
way as it was freed. Before, both failed instead.

## The checked mark

Whoever reads a page usually checks its contents before trusting them. For
a B+tree page that is the full node check, which reads every entry on the
page. Doing that on every access was 18% of the work of saving a document.
A page's bytes need the check only once, so the manager remembers the
result (decision `page-check-once`): one bit of the state word says "the
bytes of this version passed the check".

Think of a proofread stamp on a page of a phone book. The first person to
open the page proofreads it and stamps it. Everyone after sees the stamp
and just reads. Whoever takes the page out to rewrite it gets it with the
stamp removed, so the next reader proofreads the new text.

- `read_checked(id, f)` is `read` for a reader that checks: `f` is told
  whether the mark is set. If it is not, `f` checks the bytes and says
  whether they passed, and the manager then sets the mark, but only if the
  page did not change while `f` ran: the mark is set by a compare-and-swap
  against the very state word the bytes were read under.
- A writer asks its latch with `is_checked()` and sets the mark with
  `mark_checked()` after checking.
- The mark is cleared whenever the manager hands out a page's bytes for
  changing. All such bytes come from one private function, which clears
  the mark first, so no change can keep it: `PageWrite::bytes_mut`,
  `set_lsn`, a load from disk and an allocation all go through it.
- Every new version starts without the mark: releasing an exclusive latch
  (even one that changed nothing), an eviction, a load, an allocation.
  Shared latches and the clock's "not used lately" state keep it, as they
  keep the version.

The manager does not know what the check is. All readers of a page must
mean the same one; the B+tree is the only user, and means the node check
of `urdr-storage-page`. The mark lives in memory only: a page read from
disk never has it.

**Pins.** `pin(id)` keeps a page in memory until the pin is dropped. A pin
is not a latch: it blocks nobody, so it may be held across an `.await`;
only the clock skips a pinned page. `try_fix_exclusive(id)` latches a
resident, unlatched page without waiting, or returns `None`. Together they
let a change that needs several pages (a B+tree split) fetch them all
first, then latch them all without waiting in between.

**The async rule.** Fixing a page is async, because the page may have to be
read from disk, but a latch guard is a plain value and must never be held
across an `.await`. Tests register `held_latches` with the simulator's
no-await check, so a task that awaits while holding a latch fails the run.

The manager runs on one executor thread and is neither `Send` nor `Sync`.
Sharing it across threads comes with the per-core executor work.

**Reading ahead.** `prefetch(ids)` reads those of the given pages that
are not resident, up to `PREFETCH_DEPTH` (16) at once, so that fixing them
afterwards finds them in memory instead of waiting for one disk read after
another. It reads at most half the pool's capacity, so the first pages it
reads are not evicted by the last. It is only a hint: nothing is pinned or
latched, a page ID that is not allocated or lies past the end is skipped
(fixing it later reports the error), and a load is never dropped half
done. The B+tree builds on it (see `btree.md`).

## Eviction: the clock

Resident pages sit in a ring with a clock hand. When a page has to be
loaded and the cache is full, the hand moves:

- an unlocked page gets marked: "not used since I last looked";
- a marked page is evicted, or written back first if it is dirty;
- a latched or loading page is skipped.

Any use of a marked page clears the mark, so a page used at least once per
turn of the hand stays in memory. If every resident page is latched, the
hand gives up after three turns and the access fails with an error. Writing
a dirty page back counts as progress, even when another task changed the
page meanwhile, so a pool full of dirty pages that other tasks keep using
does not give up while the hand can still make room.

## Writing back: log first

A dirty page is written back when the hand evicts it and by `flush_all`.
Before the write, the manager makes the log durable up to the page's LSN
(bytes 16..24 of the page header) through the `LogFlush` trait; `Rc<Wal>`
implements it. This is the write-ahead rule: on disk, a change is never
ahead of the log that can redo or undo it.

The write itself holds no latch: the manager copies the page, flushes the
log, writes the copy, and marks the page clean only if its version did not
change meanwhile. Only one write per page is in flight at a time, because
two writes of different versions could reach the disk in either order.

`flush_all` writes every dirty page and then syncs the backend. It writes
neighbouring dirty pages together, as many in one write
as the backend takes (`StorageBackend::max_pages_per_write`: 32 for the
page store, 1 by default). It hands the backend several such runs with one
call (`max_runs_per_write`: 256 for the page store, 1 by default), at most
256 pages in all, and keeps 4 such calls in flight. The I/O pool writes the
runs of one call without coming back to the caller in between, whose
thread may be busy with a job meanwhile. Writing one page at a time waited out the disk's latency, and the
thread's wake-up after it, for every page: compacting the 100 MB
dictionary spent 2.6 of its 4 seconds writing the copy's 25,000 pages
back, at 80 MB/s, where this disk takes 600 MB/s in 256 KiB writes. Each
run is checked right before its write starts, so a page changed, evicted
or freed since it was copied is left out (it stays dirty) and splits the
run. The log is flushed once per call, to the highest LSN in it.

A checkpoint calls `flush_changed_before(redo)` between noting the redo LSN
and logging the checkpoint record. Other tasks may change pages meanwhile
(decision `checkpoints-beside-jobs`). A page left out because it changed
needs no write: its first change after the redo LSN logged its image. But a
write also leaves out a page that someone latched and did not change. So
the pages that were dirty at the start, still are, and have an LSN below
the redo LSN are written again, until there are none.

## Tests

- `vm.rs` unit tests reserve a large region, write and release slots, and
  check that out-of-range slots are refused.
- `tests/buffer.rs`:
  - eviction and reload, the clock keeping a hot page, dirty tracking,
    freeing, latch counting, and a full pool of latched pages;
  - the write-ahead rule, with a backend that fails if a page is written
    before its LSN was flushed, and with the real WAL and page store;
  - runs: with a backend that takes four pages a write, a flush of 20
    neighbouring pages with one freed in the middle writes the other 19 in
    six writes, after the log, and a second flush writes nothing;
  - the checked mark: it stays through reads, shared latches and the
    clock hand passing; it goes with the first `bytes_mut` or `set_lsn`
    under a latch, with the release of any exclusive latch, with an
    eviction and reload, and with a freed page whose ID is used again; a
    reader whose check fails leaves none;
  - reading ahead: with a backend that counts reads in flight, a prefetch
    of 20 pages plus duplicates and IDs past the end reads the 20 pages,
    16 at most at once, skips the rest, and reading them afterwards misses
    nothing;
  - a simulation suite: three tasks allocate, change, read and free pages
    and read shared pages, over a page store on the simulated disk, with
    caches of 8, 16 and 64 pages and one that holds every page. Each read
    must return the page's latest contents, and after `flush_all` the store
    must hold them too. A third of the reads use the checked mark: a page
    that carries it must hold a version some task checked and marked, never
    one written since, and a writer must find the mark gone after its
    change. Plain `cargo test` runs 100 seeds per cache size. Another run
    adds three readers that use any page ID there may be, as a task does
    that follows an old pointer.

## Hit-path benchmark

`crates/urdr-bench/benches/bufmgr.rs` measures one access to a cached page
for each access kind, and a miss for scale (the miss reads from the
in-memory backend, so it is the manager's own work plus a page copy, not
disk latency). The nightly benchmark workflow runs it. On a Linux
development container:

| Access | Time |
| --- | --- |
| `read` (optimistic) | 13 ns |
| `fix_exclusive` | 26 ns |
| `fix_shared` | 33 ns |
| miss, with an eviction | 4.7 µs |

An optimistic read is cheapest because it writes nothing: it loads the
state word, reads the page and loads the word again.
