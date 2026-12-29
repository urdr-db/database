# B+tree (`urdr-bufmgr::btree`, P0-18b)

The B+tree stores sorted key–value pairs in pages of the page store,
reached through the buffer manager. Node IDs, indexes and the catalog will
be built on it.

## Decisions

| Question | Choice | Status |
| --- | --- | --- |
| How walks stay correct while pages change | Optimistic: no latches on the way down, restart from the root if a page changed | Decided by Martin |
| What happens to pages emptied by deletes | Free empty leaves; never merge half-empty pages | Decided by Martin |
| How page changes are logged | A short note per change, plus a full page image on a page's first change after a checkpoint | Decided by Martin |
| How often a page is checked for damage | In full once per version of its bytes, not on every access (decision `page-check-once`) | Decided by Martin |
| How a compaction or backup fills its copy | Page by page from keys in order, unlogged, checkpointed before the copy is used (decision `unlogged-copies`) | Decided by Martin |

## Shape

Each page is a node in the format of `docs/storage/page-store.md`: a sorted
slotted page with two fence keys, covering keys `lower < key <= upper`.
Leaves hold the values and link to their right neighbour; inner pages hold
`separator → child` entries plus a link to the child for keys above the
last separator. A tree is named by its root page, which never moves: when
the root splits, its entries move into two new pages and the root becomes
their parent.

## Walking down: optimistic, with restarts

A lookup reads the root, picks the child for the key, reads the child, and
so on down to a leaf. It takes no latches: each page is read with the
buffer manager's optimistic `read`. Reading a page that is not cached means
waiting for the disk, and meanwhile another task may split or free the page
the walk is heading to. So at every step the walk checks that the page
still covers the key (its fences) and sits at the expected level. If not,
it starts again from the root. A walk that restarts 10,000 times reports
an error rather than spin forever.

A scan (`BTree::scan`, `scan_range` with an end key, `scan_owned`) copies
entries out of a leaf before handing them on, since an optimistic read may
run again. It copies at most up to the end key, and in batches: 16 entries
at first, twice as many each time the same scan needs more. A leaf of
small entries holds hundreds, and a lookup such as a document's chunk
directory needs about ten, so copying the whole rest of the leaf cost more
than the lookup itself. After a batch the scan reads the same leaf again
from the next key, or walks down from the root if the leaf changed.
`scan_owned` hands on the copies themselves, so `VTree::range` keeps them
without copying each key and value twice more.

## Checking a page once

Before a walk, a scan or a change trusts a page, the page passes the full
node check (`NodeRef::from_bytes`): the header, both fences and every slot
must point inside the page. A damaged page is an error, and a walk that
lands on a page that is no longer a node starts again.

The check reads every slot, so a lookup that wanted one entry out of
hundreds paid for all of them, on every level, every time, and a put paid
three times more on its leaf. Now the check runs once for each version of
a page's bytes (decision `page-check-once`). The first look at a page
that was just read from disk or just changed runs the check and sets the
buffer manager's checked mark (see `buffer-manager.md`); every later look
sees the mark and views the page as it is (`NodeRef::from_checked_bytes`).
Any change to the page clears the mark, so the changed page is checked
again before anyone trusts it.

In numbers: reading an unchanged tree checks nothing; a put or a delete
costs one check, of the leaf it changed, where it used to cost one per
level of the tree plus three. `Trees::node_checks` counts the full checks.

A put checks its leaf (or finds it checked) under the latch, logs the
change, and only then changes the page. Logging stores the record's LSN
in the page header, which clears the mark like any change; the LSN is
outside the node, and the latch is held throughout, so the node is still
as it was checked, and the insert goes ahead without a second check.

Recovery, splits building their next pages on copies, and the bulk
loader work on bytes outside the buffer manager or on pages they look at
once, and always run the full check.

## Changing the tree without waiting under a latch

The async rule says no latch may be held across an `.await`. A put walks
to its leaf, latches it, checks the leaf still covers the key, and changes
it; nothing in between waits.

A split changes three pages: the full page, a new page, and the parent.
Fetching them may wait, so the split first *pins* them (a pin keeps a page
in memory but blocks nobody, so it may be held while waiting), then
latches all three with `try_fix_exclusive`, which never waits, re-checks
that the parent still points to the page, and changes them. If the parent
has no room for the separator, the parent is split first and the split is
tried again. A split that finds the tree changed frees its new page and
retries.

A put that found its leaf full lets go of it before it splits it, so
another task may split the leaf, or delete from it, first. The leaf that
covers the key may then hold a single entry or none, and has room (an
entry is at most an eighth of a page). The split leaves such a leaf alone
and the put goes on. It used to report the leaf as damaged, which failed
the write though nothing was wrong; `urdr-nodestore/tests/concurrent.rs`
found it.

## Deletes

A delete removes the key from its leaf. If the leaf becomes empty and its
left neighbour has the same parent, the neighbour takes over the empty
leaf's key range (its upper fence and right link), the parent drops the
empty leaf's entry, and the page is freed. Otherwise the empty leaf stays
and later inserts reuse it. Pages are never merged, so a tree that shrank
may hold half-empty pages; a rebuild compacts it.

## Logging and recovery

Every change is logged before it is made, and the page LSN records the
last change, so the buffer manager writes a page only after its records are
durable.

| Record | When | Body |
| --- | --- | --- |
| `BTREE_PUT` (8) | a put | page ID, key length, key, value |
| `BTREE_DEL` (9) | a delete | page ID, key |
| `PAGE_IMAGE` (5) | first change of a page after a checkpoint, before its note | page ID, page bytes |
| `BTREE_SPLIT` (11) | a split | parent, page and new page IDs; where the page was cut; the separator and the parent entry that now points to the new page (or none, when the new page becomes the parent's link); the new page's bytes |
| `BTREE_PAGES` (10) | a root split, unlinking an empty leaf, a new tree | for each page: page ID, page bytes |

**Why full images.** A crash can tear a page that was being written: half
old, half new. A short note cannot be applied to a torn page. The image
logged on a page's first change after a checkpoint gives recovery a whole
page to start from; the notes after it bring it up to date. Pages not
changed since the checkpoint were written whole by the checkpoint and not
since, so they cannot be torn.

**Why one record for a split.** A split rewrites several pages that must
agree: the parent routes keys to the pages whose fences cover them. With
one image per page, a crash could keep the new child but not the new
parent, and walks would restart forever. One record is kept whole or not
at all. (The crash suite found this.)

**Why a split is described, not copied** (decision 71). Splits used to log
images of all three pages, half of the log of a dictionary load. Now a
`BTREE_SPLIT` record holds only the new page's bytes: recovery cuts the
split page again from its state before the split (cutting is
deterministic) and adds the logged entries to the parent. Both need that
earlier state whole, so, as for a put, the split logs a page's image first
when it is the page's first change after a checkpoint. The new page has no
earlier state, so its bytes are logged; zero runs (`docs/storage/wal.md`)
leave out its empty half. Recovery checks that the cut gives the logged
separator and reports corruption otherwise.

The cut (`Node::split_bytes`) writes both halves by appending the entries
in key order straight from the full page (`push_last`), without copying
them out or searching for each one's place. It writes the same bytes as
inserting each entry into the fresh pages did, which a property test checks
for leaf and inner pages, with and without fences, dead space and links. So
a log written before the change replays to the same pages. This took 40%
off the cost of a split.

**Where a page is cut.** A full page is cut in the middle, except in two
cases where keys arrive in order:

- When the new key comes after every key on the page, 90% of the entries
  stay and the new page starts nearly empty. New documents and appended
  index entries thus leave pages 90% full instead of half full, which also
  means fewer splits.
- When keys arrive in order in the middle of a leaf, the leaf is cut right
  where the new key goes. `Trees` remembers the key last put into each leaf
  (in memory, for up to 4096 leaves); when the new key's neighbour on the
  left is that key, the leaf keeps everything up to it and the new key, and
  the next keys in the run keep filling the same page. This is how indexes
  grow during a load: each new document adds entries at the end of its run
  under every path, and each run sits in the middle of a page with the
  next path's entries after it. Cut in the middle, the half behind each run
  stayed half full for good; in the 10 MB dictionary load this cut leaf
  pages by 12%, and their average fill went from 61% to 69%.

The cut point is not logged as a choice: the split record carries it, so
recovery cuts the same way without the in-memory hint.

**The checkpoint** (`Trees::checkpoint`): note the log's end LSN as the
new redo start, *then* write every changed page and sync, log the
checkpoint, and drop the log before it. The redo start moves first so a
page changed while pages are being written still logs an image. In the
server, jobs go on during a checkpoint (decision
`checkpoints-beside-jobs`). One that begins while another runs waits for
it, because ending a checkpoint drops the log that would repair what an
older one is still writing.

**Recovery** (`btree::recover`, after `PageStore::open_with_wal` and before
the buffer manager starts): each page starts from its latest image in the
log, or from its copy on disk; every note newer than the page's LSN is
applied in log order; the result is written and synced. A page's state is
dropped where the log frees it: what came before belongs to its old life,
and the page may come back as an undo or status page that this replay must
not overwrite. Pages freed later in the log are skipped. Running it twice
gives the same result.

A page allocated for a split whose record did not survive a crash stays
allocated but unused; a later space check can reclaim it.

## Reading ahead

A write to a large tree usually waits for one leaf read from disk, and a
document's index entries scatter over many leaves, so storing one document
into a large database used to read thousands of leaves one after another.
`BTree::prefetch(t, keys)` reads the pages that the keys lead to first,
level by level from the root down: it sorts the keys, groups them by the
child each one goes to, and reads each level's pages at once with
`BufferManager::prefetch`. The puts, gets or deletes that follow then find
their pages in memory. Nothing is latched or pinned, so a page that splits,
merges or is evicted meanwhile only costs a read later; a page that is
gone is skipped.

`urdr-txn`'s `VTree::prefetch` calls it when there are at least eight
keys. The value, range and full-text indexes call it with every key a
document adds or removes before they write them.

How much it saves depends on the disk. On a disk that serves many reads at
once (NVMe), the reads overlap; on one capped at a fixed number of random
reads per second, as some cloud volumes are, it saves little. On the test
VM (about 1,400 random 8 KB reads per second whatever the parallelism),
storing one 170 KB file into a 1 GB dictionary went from about 2.2 s to
about 1.8 s: the value index's 2,400 or so leaf reads still took about a
second.

## Sorted puts

`BTree::put_sorted(t, items)` stores a batch of entries as a loop of `put`
would, but it walks from the root once for each leaf the keys fall in, not
once for each key. Under the leaf's latch it checks the page once, then
puts the keys that follow while the leaf covers them and they fit. Each
put still logs its own `BTREE_PUT` record, so the log, recovery and the
page images are as for `put`. The page LSN is set once, to the last
record's, which is safe because the latch is held from the first record
to there, so the page cannot be written back in between. When a key does
not fit, the leaf is split as `put` would split it and the walk starts
again from that key. The keys may come in any order; sorted, each leaf is
visited once. `BTree::get_sorted(t, keys)` reads values the same way, one
walk for each leaf.

## Bulk loads

`BulkLoad` fills an empty tree from keys in strictly increasing order
(decision `unlogged-copies`). It packs each leaf to 90% of the space for
entries and fences, counting the key prefix the page stores once,
writes it to a new page and links the leaf before it to it. Each written
page passes its upper fence and ID to the level above, which is built
the same way; the leaves' fences are the same truncated separators a
split would choose. When the highest level has one page left, it goes
into the tree's root page, so the root keeps its page ID. If a page
turns out not to fit, because its fences share a shorter prefix than
estimated, it ends one entry earlier.

Nothing is logged, which breaks the rule above on purpose: the only
user is the copy of a compaction or backup (`Database::copy_files`),
which nothing reads before a checkpoint has written back and synced
every page, and which is deleted if a crash comes first. After that
checkpoint, the first change to a loaded page logs its image like any
other page's. `Trees::stop_logging` does the same for every other change
to the trees of such a copy: a compaction puts what changed meanwhile
into it (decision `online-compaction`).

**Replacing a tree** (decision `bulk-import`). `BTree::replace_with(t,
built)` swaps the contents of a live tree for those of a tree a
`BulkLoad` filled, once a checkpoint has written `built`'s pages to
disk. One `BTREE_PAGES` record makes the tree's root a copy of `built`'s
root, so the root keeps its page ID; then `built`'s root page and every
other page of the old tree (listed first with `BTree::pages`) are freed.
Recovery replays that record on top of the pages on disk. A crash before
it leaves the old tree whole; after it, the new one, and maybe old pages
still allocated. Nothing may use either tree meanwhile: `urdr-txn`'s
`Rebuild` holds off transactions.

## Tests

`crates/urdr-bufmgr/tests/btree.rs`:

- **Simulation:** three tasks put, delete, get and scan keys that
  interleave in the same leaves, with caches of 8 and 64 pages and one that
  holds the whole tree. Half the scans stop at an end key. Each task's keys must match its own sorted map at
  every step; the tree must survive a checkpoint and a reopen. The
  simulator fails a run if a task awaits while it holds a latch.
- **Scans:** over leaves of hundreds of small entries, scans from six
  starts to five ends, stopped after 1 to 10,000 entries (around every
  batch boundary), give exactly the entries of a sorted map.
- **Checking once:** over a tree held in memory, reading every key again
  by lookup and by scan runs no full check; 3,000 puts run at most 3,000,
  also when each follows a get of its key, as a transaction's writes do;
  deletes run one each.
- **Damage:** a leaf that was checked and trusted is damaged through a
  latch. The next get, put and delete of a key on it report the damage;
  so does a get after the page was written out, pushed out of a 16-page
  cache and read back. Once repaired, the leaf works again.
- **Depth:** 20,000 keys build a three-level tree; deleting 90% of them
  frees leaves and keeps the rest.
- **Fill:** keys arriving in order in 16 places at once take less than 1.3
  times the pages their bytes need (middle cuts took about twice as many).
- **Bulk loads:** trees of 0 to 20,000 keys in groups with long shared
  prefixes, built over a 32-page cache, hold exactly their keys, take
  less than 1.3 times the pages their bytes need, grow at least three
  levels at 20,000 keys, take logged puts and deletes after a checkpoint,
  and keep all of it through a crash. Keys out of order and a tree that is
  not empty are errors.
- **Replacing:** a bulk-loaded tree replaces a 3,000-key tree under its
  root; the freed pages take a tree as big again without the file
  growing, and the new contents survive a crash.
- **Sorted puts:** over 40 seeds, 12 batches of up to 400 entries, some
  large enough to split a leaf every few puts, some unsorted with repeats,
  go into one tree with `put_sorted` and into another with a loop of
  `put`; the trees must hold the same entries after each batch and after
  recovery from the log alone, and `get_sorted` must agree. The simulation
  runs again with tasks that also put sorted batches of up to 80 keys, and
  the crash suite runs again with batches of up to 120 keys, which a crash
  may cut at any point.
- **Reading ahead:** the simulation runs again with tasks that read ahead
  the keys they are about to use. Over a 256-page cache, a 20,000-key tree
  whose pages another tree pushed out reads its leaves for 40 scattered
  keys ahead, after which getting and putting them misses at most 4 pages.
- **Crashes:** a worker puts and deletes, sometimes flushes the log and
  sometimes checkpoints; a crash at a random moment drops, tears and
  reorders unsynced writes, three times per seed. After each recovery the
  tree must equal the state after some prefix of the operations that
  includes every acknowledged one. A second sweep also fails 2% of syncs,
  and another takes checkpoints in two tasks beside the changes.
  Plain `cargo test` runs 300 seeds; the nightly and release workflows run
  10,000.
