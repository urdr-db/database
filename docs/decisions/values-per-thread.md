# A value belongs to one thread

Taken on 27 Nov 2026 by the maintainer, after the ten stylesheets of the
comparison were run on one, two and four threads (pull request #778).

Decision `query-cores` let the turns of a loop run on several threads,
and its prototype already said what would hold that back: the threads
share counters. Measured on main with #774, four threads against one:
TEI to HTML 1.4 times faster, `sort` 1.08 times, and the other seven
slower, by 13% (`identity`, `keys`) up to 2.4 times (`number`); on two
threads `number` took three times as long. The outputs were the same
byte for byte on every number of threads.

## The cause

A value of the data model holds what it points to by a shared count:
a node handle its tree, a sequence its items, a map its entries, a
name and a string their text (`std::sync::Arc`). Taking a value adds
one to the count and dropping it takes one off, and both write the
same memory whoever does it.

- The work is the same: `odd2odd` runs 5.25 thousand million
  instructions on one thread and 5.38 on four.
- One run of it changes such a count about 29 million times (read from
  the instruction profile).
- One change costs about 10 ns when one thread makes it, about 55 ns
  when two threads write the same count and about 120 ns with four
  (measured on the 4-core machine the comparison ran on; plain work
  without counts runs at full speed on all four cores there).
- In stack samples the threads were at such a count in a third of the
  samples on four threads and in an eighth on one. Most were the count
  of the source document's tree; names, strings and sequences were the
  rest.

So about a fifth of one thread's time goes into the counts, and on
several threads the same counts take longer than everything the
threads save. A second, smaller cause is turns that wait for their
place in the order because they write to what the run shares; that one
is not touched here.

## The choices

The maintainer was shown three designs and chose the first.

- **Each thread counts for itself (chosen).** A value is held by counts
  that belong to one thread (`std::rc::Rc`), which cost about 1 ns and
  never wait. A value takes a second form, with shared counts, only
  where it crosses to another thread or is kept where several read it.
  Memory is freed as it is today. A value that would cross threads in
  its own form does not compile, so a missed crossing is a compile
  error and not a wrong result.
- **The query owns its trees.** Nodes would be plain references with no
  count at all, the fastest (an estimated 3 to 10% over the first). But
  a tree a query builds and drops would stay until the query ends,
  every value type would carry a lifetime through nearly every function
  signature, and names, strings and sequences would need a fix of their
  own.
- **A stand-in per thread.** Each thread would read a shared document
  through a tree of its own that passes every question on. Small, but
  one thread gains nothing and it covers documents only.

No `unsafe` in any of them. The form that crosses threads is one the
compiler accepts by itself: it is built from `Arc` and from values that
are `Send`, and there is no `unsafe impl Send` on anything that holds a
value of one thread.

Until this is on main and the ten stylesheets gain, a query stays on
one thread unless a host asks otherwise: step 6 of `query-cores` stops
after its second part, and the engine's default and the request option
(parts 3 and 4) wait.

## How it is built

1. **The form that crosses threads** (`urdr_xdm::sent`): `SentNode`,
   `SentItem`, `SentSequence`, `SentMap` and `SentArray`, made with
   `to_sent` and read with `to_local`. A node is its tree and its key
   in it, so identity and document order hold on every thread; a map
   keeps the order of its entries. Done.
2. **The check build.** With `--cfg urdr_local_values` a node handle
   cannot cross threads, and so no item, sequence, map or array can.
   The build then fails at every place where one still does, and those
   places are the list of what is left. It is never a build that ships;
   without the flag a value is built as before. Done; it stops in
   `urdr-xq-exec` today.

   ```sh
   RUSTFLAGS='--cfg urdr_local_values' cargo check --workspace --keep-going
   ```
3. **Every crossing uses the form.** The turns of a divided loop (the
   items, the variables of the call, what a turn gives), the tables a
   run shares (global variables, memo results, filter indexes), function
   items, kept runs, the values a compiled stylesheet holds, the engine's
   caches. No behaviour changes, and each pull request leaves fewer
   places in the check build.
4. **Helper threads that live as long as the run**, so that a thread
   reads a shared value into its own form once and not for every loop
   it helps with.
5. **The counts change**, one kind of value at a time (node handles
   first, then sequences, maps and arrays, function items, names and
   strings), each measured on one thread and on four.
6. Then the ten stylesheets are measured again, and parts 3 and 4 of
   `query-cores` follow with the back-off for loops that do not gain.

## What a value costs to send

`to_sent` and `to_local` walk the whole value, and a map is hashed
again when it is read. So a value is sent where it is kept, once, and a
reader keeps what it read: a thread's own table of the global variables
it has read is what makes a key table cost one reading per thread, not
one per lookup.
