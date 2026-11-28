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

Until this was on main and the ten stylesheets gained, a query stayed
on one thread unless a host asked otherwise: step 6 of `query-cores`
stopped after its second part. With step 5 below done, the engine's
default is back (part 3); the request option (part 4) follows.

## How it is built

1. **The form that crosses threads** (`urdr_xdm::sent`): `SentNode`,
   `SentItem`, `SentSequence`, `SentMap` and `SentArray`, made with
   `to_sent` and read with `to_local`. A node is its tree and its key
   in it, so identity and document order hold on every thread; a map
   keeps the order of its entries. Done.
2. **The check build.** With `--cfg urdr_local_values` a node handle
   could not cross threads, and so no item, sequence, map or array
   could. The build then failed at every place where one still did, and
   those places were the list of what was left. Done, and gone with
   step 5: a node handle now cannot cross threads in any build, so the
   ordinary build is that check.
3. **Every crossing uses the form.** No behaviour changes, and each
   pull request leaves fewer places in the check build.
   - **The evaluator** (`urdr-xq-exec`). Done; the check build passes
     the crate and its tests. What crosses there:
     - *A divided loop*: the loop's items, the variables of the call
       and the dynamic context go to the helpers in the sent form
       (`Seed`), and each helper reads them as values of its own; what
       a turn gives (its items, traces and updates) comes back on a
       tape of sent values.
     - *The run's tables* (`Wide`): the values of global variables, the
       results of `memo` functions, compiled `xpath:evaluate`
       expressions, what a program was started with, filter indexes,
       `ft:score` scores, result documents.
     - *Kept runs*: the run keeps its dynamic context in the sent form,
       and each thread that calls into it has a context of its own
       (`evaluate_kept` takes the context by value).
     - *Function items*: the body says how it crosses
       (`FunctionBody::to_sent`, `SentFunctionBody::to_local`); an
       inline function takes the variables it closed over along.
     - *Errors*: the value `fn:error` was given (`$err:value`) is kept
       in the sent form, so an error may go to any thread.
     - *Pending updates* have a sent form (`SentUpdates`), and a
       Schematron schema keeps the nodes of its `let` elements in it.
   - **The stylesheet processor, the engine and the runners.** Done;
     the check build passes the workspace with its tests. What crosses
     there:
     - *A compiled stylesheet* is kept for other requests, so it keeps
       the values of its static variables and parameters in the sent
       form (`urdr_xslt::static_eval::KeptStatics`), and each run reads
       them as values of its own. The compiler works on values of its
       thread and makes the sent form once, when the stylesheet is
       finished.
     - *The messages of a transformation* (`urdr_xslt::Messages`) wait
       in the sent form for the thread that takes them.
     - *Documents a run keeps*: a source read again with other
       whitespace rules is kept as its tree, one count per tree and
       not one per node taken; a tree built again for a schema as a
       sent node.
     - *The engine*: the documents a query reads from files and those
       it reads late, the nodes its index scans and full-text searches
       found, and the items of a result that wait for the caller to
       pull them.
     - *The hosts of the test runners and the offline validator*: the
       documents and collections of a test environment, and the
       documents parsed for a transformation in the browser.
4. **Helper threads that live as long as the run.** Done. A helper
   was a thread started for one loop and ended with it, so it read the
   run's dynamic context, its global variables and its `memo` results
   into values of its own for every loop it helped with, and built its
   indexes again. Now a run keeps its helpers
   (`division::Helpers`): one is started when a loop needs a thread
   and none is free, and then waits for the next loop with everything
   it has read and built. What it was in the middle of for the last
   loop (the calls it counted, the variables being computed) is
   replaced by what the next loop sends.
   - The helpers end when no evaluation is in the run any more
     (`division::Using`): the thread that began the run has let go of
     it, and no call into it as a kept run is going on. So a run that
     has ended and is kept has no thread waiting for it, and a call
     into it that divides a loop starts its own.
   - What a loop gives its helpers is owned by a count or in the sent
     form: the turn's steps (`steps::Turn`), the call's variables, the
     loop's items. The run's dynamic context is sent once for the run.
   - The thread that came to a loop still waits, when the loop ends,
     until every helper has stopped working for it.
   - Measured on the TEI stylesheets (4 cores, transformation time,
     before and after): TEI to HTML 5.2 s on one thread both times,
     4.75 s and 4.55 s on two, 2.65 s on four both times; `odd2odd`
     level on one and on four. By itself the step gains little, as
     expected: the threads still write the shared counts, which is
     what step 5 ends.
5. **The counts change**, one kind of value at a time (node handles
   first, then sequences, maps and arrays, function items, names and
   strings), each measured on one thread and on four.
   - **Node handles.** Done. A thread holds a tree once by the count
     all threads share (`urdr_xdm::LocalTree`), and its handles count
     that hold: a clone of a handle writes memory only its thread
     writes. Whatever makes many handles of one tree makes them from a
     hold (`LocalTree::node`, `NodeHandle::other`); a node that arrives
     alone, such as a sent node being read, finds the hold its thread
     has by the last few trees it asked for (`NodeHandle::of`), so a
     thread that reads a thousand nodes of one document takes the
     shared count once. `NodeHandle` is no longer `Send` or `Sync`, and
     with it no item, sequence, map, array or function item is: the
     compiler now refuses in every build what the check build of step 2
     listed.
     Measured (4 cores, transformation time, before and after): TEI to
     HTML 5.27 s to 5.10 s on one thread, 4.54 s to 4.12 s on two,
     2.64 s to 2.09 s on four; `odd2odd` 0.98 s to 0.87 s on one,
     1.07 s to 0.94 s on two, 1.02 s to 0.65 s on four. So one thread
     gains too, and `odd2odd` is faster on four threads than on one
     for the first time.
   - **Sequences, maps and arrays.** Done. The storage of a long
     sequence, of a map (its trie too, when it is a large one) and of
     an array is held by counts of the thread (`Rc`). No thread but
     the one that made them wrote these counts any more since step 3,
     so this takes away the cost of a count that could be shared, not
     a write that was: measured as above, TEI to HTML 5.08 s to 4.97 s
     on one thread and level on four, `odd2odd` 0.94 s to 0.92 s on
     one and 0.73 s to 0.66 s on four.
   - **Function items.** Done. A function item and its body are held
     by counts of the thread (`FunctionItem::new` takes an
     `Rc<dyn FunctionBody>`); the sent form keeps its shared counts.
     With the three kinds switched, the ten stylesheets on one, two
     and four threads, fastest transformation in ms, before (step 4)
     and after:

     | | one | two | four |
     |---|---|---|---|
     | `odd2odd` | 1010 / 910 | 1023 / 901 | 1027 / 622 |
     | `odd2relax` | 751 / 674 | 831 / 758 | 637 / 354 |
     | TEI to HTML | 5191 / 5060 | 4971 / 4254 | 2754 / 1959 |
     | identity | 200 / 202 | 206 / 202 | 200 / 196 |
     | group | 1080 / 937 | 1138 / 1003 | 1132 / 881 |
     | sort | 1322 / 1313 | 1318 / 1336 | 1310 / 1286 |
     | keys | 129 / 121 | 215 / 204 | 128 / 117 |
     | number | 580 / 565 | 1563 / 1498 | 920 / 659 |
     | templates | 189 / 166 | 216 / 190 | 156 / 75 |
     | stream | 6 / 6 | 6 / 6 | 6 / 6 |

     On four threads nine of the ten are level with one thread or
     faster; `number` is 17% slower, and on two threads `number` and
     `keys` are much slower than on one. What is left there is not a
     count. In a divided loop the thread that came to the loop had
     stopped running turns itself: a helper that ends a turn takes the
     next before that thread has woken, so it only waited for one turn
     after another and handed them on (in `keys`, 29 of 2,446 turns
     run in place and 2,312 waits). On two threads that is one thread
     working and a wake for every turn.
   - **The front keeps its share.** Done, in `division.rs`: the thread
     that came to the loop keeps a run for itself whenever it would
     wait, and the threads take short turns in runs. Fastest
     transformation in ms on one / two / four threads after it:
     `odd2odd` 899 / 806 / 661, `odd2relax` 678 / 464 / 327, TEI to
     HTML 5201 / 2775 / 1793, identity 202 / 208 / 209, group
     960 / 974 / 888, sort 1228 / 1245 / 1205, keys 115 / 115 / 99,
     number 558 / 616 / 520, templates 168 / 127 / 67, stream
     6 / 6 / 6. Two threads are now level with one or faster on all
     but `number` (10% slower).
   - **Runs that take two milliseconds, and small results kept by
     their thread.** Done. What `number` lost was first thought to be
     the tables `xsl:number` keeps being read into each thread's own
     form; reading them in place gained nothing when it was measured.
     There were two causes. The runs were sized by checks of the stop
     signal, and a turn of `number` makes so few checks that a run was
     a tenth of a millisecond: the threads handed over thousands of
     times a second, and a thread that waits sleeps and wakes with
     little of what it worked on at hand. A run now gets as many
     turns as took about two milliseconds in the runs before it. The
     clock read for that decides only which thread runs a turn;
     whether a loop is divided still depends on no clock, and no
     result depends on either. And `xsl:number level="multiple"`
     keeps one small table per parent (38,000 in the test document),
     each of which went through the run's locked table: a result
     that made no tree, wrote nothing and was little work is now
     kept by the thread that computed it. Fastest transformation in
     ms on one / two / four threads after both: `odd2odd`
     857 / 790 / 727, `odd2relax` 689 / 470 / 314, TEI to HTML
     4746 / 2872 / 1700, identity 205 / 206 / 216, group
     965 / 941 / 875, sort 1222 / 1233 / 1234, keys 114 / 110 / 104,
     number 530 / 442 / 357, templates 165 / 104 / 70, stream
     6 / 6 / 6. None of the ten loses on two threads or on four
     beyond what two runs of the same build differ by (identity and
     sort, whose loops are not divided).
   - **A loop that does not gain goes on alone.** Done. The ten had
     no such loop on the machine they were measured on, but the XSLT
     3.0 suite has: a loop that reads a document in every turn
     (`catalog-012`) took 1.0 s on one thread, 1.4 s on two and 1.8 s
     on four, because a turn that reads a document comes to the front
     first, so the threads ran one at a time with a sleep and a wake
     between them. And on a second machine three of the ten were
     still 7% to 20% slower on several threads (`number`, `odd2odd`,
     `keys`), with every thread at work. Neither shows in a count, so
     a divided loop that lasts is timed, tried on one thread for two
     milliseconds, and timed again; if it got through no more divided
     than the one thread did, by its turns and by what they made, it
     goes on alone and is not divided again in the run
     (`division::Judged`, and the evaluation page). The document loop
     takes 1.00 / 1.06 / 1.06 s after it. The trial holds the helpers
     back for those milliseconds once for each loop of a run, which
     the ten show as nothing to 5% on two and four threads. This is
     the back-off of `query-cores`; whether a loop is divided the
     first time still depends on no clock, and no result depends on
     the trial.
   - **Threads that work one at a time.** Done. The trial did not
     find every such loop: two cases of the suite that read a file in
     every turn and then work on it for a millisecond (`catalog-005`,
     `catalog-006`) were still 20% to 30% slower on two and on four
     threads, though nothing in them was done twice (4% more with
     every thread on one processor). One thread worked at a time, on
     a different processor with every turn, and eight turns of a
     trial were too few to tell that from turns that differ. So the
     time the threads work is added up while the pace is measured,
     and a loop whose threads worked for less than five quarters of
     the stretch between them goes on alone without a trial.
     `catalog-005` on one / two / four threads: 9.6 / 10.7 / 12.0 s
     before, 9.7 / 9.5 / 9.7 after; `catalog-006`: 8.1 / 8.1 / 10.1
     before, 7.8 / 8.0 / 8.0 after. The ten are level.
   - **Work no thread does twice.** Done. With the threads kept to
     one processor, where none gains from another, the ten still took
     10% to 60% longer on four threads than on one: work that the
     threads did more than once. Two kinds were found. The threads of
     a loop come together to the table every turn needs (of a key, of
     `xsl:number`) and each built it; now the first claims the call
     and the others wait for its result (`eval::Claims`). And every
     helper read every variable of the call the loop is in, though
     the turns read few of them; now a loop sends the variables its
     turns read (`steps::Turn::reads`). `number` on one / two / four
     threads: 566 / 445 / 364 ms before, 550 / 414 / 286 after;
     `group`: 953 / 929 / 879 before, 950 / 873 / 819 after; the
     others are level.
   - **Tables read where they are kept.** Done. Every thread that
     read the table of a key or of `xsl:number` from the run's tables
     made a whole map of its own of it, to look a few keys up. A map
     of more than 32 entries is now read in its sent form (see "What
     a value costs to send"). With the threads kept to one processor
     `keys` on four threads does about a tenth more work than on one
     (a fifth before) and `number` 5% (11%); on four processors
     `number` takes 269 ms (292 before) and `keys` on two 105 (112).
   - **Variable bindings.** Done. The list of a call's local
     variables (`eval::Env`) was the last shared count that held
     values of one thread; it is a count of the thread now, and
     clippy's `arc_with_non_send_sync` finds no other in the
     workspace.
   - **Names and strings** are not changed: an atomic value and a
     name are the same thing in a plan, in a value and in the sent
     form, so they keep the count that may be shared. Whether the
     threads meet on those counts often enough to matter is measured
     when the default of four threads is brought back.
6. Then the ten stylesheets are measured again, and parts 3 and 4 of
   `query-cores` follow. Part 3, the engine's default and the server
   settings, is done; part 4, the request option, is next.

## What a value costs to send

`to_sent` and `to_local` walk the whole value, and a small map is
hashed again when it is read. Four things keep that from being paid
where it buys nothing.

- **One thread pays nothing.** A run keeps the values of its variables
  and the results of its `memo` functions to itself, and the run's
  tables stay empty, until another thread may read them: when the
  first loop of the run is divided, or when the run has ended and is
  kept. Then the thread writes what it has into the tables once
  (`Shared::open`), and from then on every thread writes there what it
  keeps. A query that one thread runs from beginning to end never
  makes the sent form of anything but an error's value.
- **A long sequence crosses once.** Each thread of a run keeps which
  sequences it has sent and read, each with its sent form
  (`urdr_xdm::Crossed`). Sending the same sequence again gives the
  form made the first time; reading the same form again gives the
  sequence made of it then, with the same storage, so what a thread
  knows about a sequence by its storage (an index over it) stays
  known. A form that comes back to the thread that made it is the
  sequence it was made of. Nothing lives longer for it: a pair is
  forgotten when the side it was made from is gone.
- **What a value holds twice is sent once.** Within one sending
  (`Sending`) and one reading (`Reading`), storage that is held in
  several places (a sequence in two variables, a map in two arrays,
  the variables two inline functions closed over) takes its other form
  once and is shared again on the other side. Without that a chain of
  inline functions that each close over the one before would double
  with every link.
- **A large map is read where it is kept.** The table of an `xsl:key`
  has an entry for every value in a document, and a thread that helps
  with a loop looks a few of them up. Reading a map of more than 32
  entries makes no copy: the reader's map (`XdmMap`, its far form)
  holds the sent form, finds a key in a table of the keys' places
  that the first thread to look one up makes for all threads
  (`SentMap::place`), and makes its own value of an entry the first
  time it reads that entry, which it keeps. `map:put` and
  `map:remove` on such a map first make it a persistent map of the
  thread, with every entry in its place. Sent on, it is the form it
  was read from. The sent form is never written once it is made, but
  for that table of places, which is made once behind a lock that is
  taken only then. What is given up: storage that two entries of such
  a map share is read once for each entry.

A reader keeps what it read: a thread's own table of the global
variables it has read is what makes a key table cost one reading per
thread, not one per lookup.

## What is not the same on the other side

Nodes are: a node is its tree and its key, and the tree is not copied.
Atomic values are. A map, an array and a sequence are equal to what
was sent and have storage of their own (a large map the storage of
the entries it has read). A function item is a new item
(XPath has no way to ask whether two function items are the same
one); the clones of one item within one value stay clones of one item.
