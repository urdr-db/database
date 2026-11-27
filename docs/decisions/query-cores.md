# A query may use several cores

Taken on 27 Nov 2026 by the maintainer, after the performance review of
25 Nov (finding Q4: the work an evaluator does for each item) and a
prototype measured that day.

One thread evaluates a query. A transformation of a large document is a
long row of loops whose turns do not depend on each other (the children
of an element, each given to its template), and the other cores of the
machine wait meanwhile. The prototype ran such turns on several threads:
the TEI Lite guidelines to HTML took 5.2 s on one thread and 2.3 s on
four, with the same output byte for byte and 275 MB of memory at the
peak instead of 202 MB. What held it at 2.3 times and not nearer 4 is
that the threads still share counters (how many hold the source tree, a
name, a string) and take turns writing them. The prototype was never
meant to be merged: it put every table of a run behind a lock, which
cost one core 10 to 14% on plain queries.

The choices:

- **Inside one query.** The turns of a loop that do not depend on each
  other may run on several threads. Several queries at once already use
  several cores; this is for the one long query.
- **In safe Rust.** No `unsafe` and no generated code, as for the
  prepared steps before it. The threads come from `rayon`, which the
  plan lists.
- **For the server too, with a cap.** A host option, a server setting
  and a request option from the start, not a tool of the command line
  first. A query may use up to a set number of threads, and all queries
  of a server together up to another. The request option is a protocol
  field, so every tool gets it (decision `tool-parity`).
- **The same on every run.** A tree built in a divided loop gets its
  identifier from its place in the query (which loop, which turn), not
  from a count of the process. So the order of nodes of different
  trees, `generate-id` and everything built on them are the same on one
  core and on four, run after run. The other choice, never dividing a
  loop in which such an identity can be seen, would have left 556 of
  the 755 loops of the TEI stylesheets on one core, the heavy ones
  among them (counted by an analysis of the stylesheets that is not
  merged yet; an upper bound, since it counts every rule of a mode a
  loop can enter, and most turns never ask for an identity).
- **Record and replay.** What a turn sends outside (`xsl:message`,
  `fn:trace`, a result document) is kept with the turn and handed on in
  the order of the turns when they have ended. Of two turns that fail,
  the error of the earlier one is raised. So a host sees what one core
  would have shown it.
- **Each value its own lock.** A value computed once for the run (a
  global variable, the table of a key) is computed by the thread that
  needs it first, and the others wait for that value only; two such
  values may be computed side by side, and loops inside them may be
  divided. Threads could then wait for each other in a circle, so a
  thread checks before it waits whether its wait would close one, and
  raises the error one core raises for a value that depends on itself
  (`XQDY0054`, `XTDE0640`). A waiting thread also wakes regularly to
  look at its time limit and at cancelling, so a mistake in that check
  cannot hold a thread longer than the query's time limit. The other
  choice, one such value at a time, was simpler and was not taken.

One core must not pay for it: every step is measured on one core before
and after, with the conformance suites unchanged, and a query that is
not divided runs as it does now.

The steps, each a pull request of its own:

1. The state of a run is split into what one thread has to itself and
   what all threads of a run share
   ([evaluation](../query/evaluation.md#the-state-of-a-run)). Done; one
   thread still evaluates a query.
2. A run that ended and is kept can be called from any thread, each
   thread with a state of its own for it. Done; a thread will join a
   run that is still going in the same way.
3. Trees are numbered by their place in the query
   ([evaluation](../query/evaluation.md#where-a-tree-was-made)). Done
   for the trees a turn makes; nothing enters a scope yet. The place of
   a tree that belongs to the whole run (a global variable's value, a
   `memo` result, a document) comes with step 5.
4. Messages, traces and result documents are recorded and replayed.
5. Loops are divided, behind a host option, with the locks above. Every
   test of the evaluator that compares two ways of running a query then
   also compares one core with several.
6. The server setting and the request option with their caps, in every
   tool.
