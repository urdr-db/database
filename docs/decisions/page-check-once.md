# Check a page once per version

Taken on 25 Nov 2026 by the maintainer, from the performance review of
that day (item W1, decision C).

Before any code trusts a B+tree page, the page passes a full check: its
header, both fence keys and every slot must point inside the page. That
check stays. What changes is how often it runs: once for each *version*
of a page's bytes, instead of on every access.

- The buffer manager keeps a *checked mark* for every page in memory, one
  bit in the page's state word next to its version.
- The first reader of a page that was just read from disk, or just
  changed, runs the full check and sets the mark. Later readers see the
  mark and skip the check.
- Every change clears the mark: the manager clears it whenever it hands
  out a page's bytes for writing, and a new page version (the release of
  an exclusive latch, an eviction, a load, an allocation) starts without
  it. A reader sets the mark only if the page did not change while it
  was checking, in one compare-and-swap with that test.
- The mark is in memory only. Nothing on disk changes, and a page read
  from disk is always checked.
- A read-only view of a page never reads outside the page and never
  panics, whatever the bytes are. On a checked page that makes no
  difference; it is a second net, so that a reader who ever saw bytes
  that were not checked after all gets a wrong answer, which the version
  test of an optimistic read throws away, and not a crash.

Why: the check reads every slot, and a lookup that needs one entry of a
page with hundreds ran it on every level of the tree, every time; a put
ran it on its leaf three times more. It was 17.7% of the work of saving
one document into the 100 MB dictionary, 5.7% of a bulk load and 2.9% of
a lookup. Damage can only appear when a page comes from disk or is
changed, and those are the moments the check still runs.

Chosen over checking only the header and then each entry as it is used
(about the same gain, but the checks spread over many places, one is
easily forgotten, and damage in an entry nobody reads goes unnoticed
longer) and over keeping the check on every access (nothing to get
wrong, but the cost stays for good).

The cost: one bit of the page version (55 bits are left), and a rule
every change to the buffer manager's state word must follow: a step
that keeps the version keeps the mark, a step that makes a new version
drops it. A step that gets this wrong in the safe direction (drops the
mark) only costs one more check.
