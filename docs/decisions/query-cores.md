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
  prepared steps before it. The threads were to come from `rayon`,
  which the plan lists. As built they are the standard library's scoped
  threads, started for a loop and ended with it: a turn must be able to
  nest calls as deeply as it could on the thread that came to the loop,
  so each thread is given the stack that takes, and a thread that waits
  must not be handed other work meanwhile, because what a thread keeps
  of the turn it runs is the thread's. `rayon` gives every thread one
  stack size and lets a waiting thread run another job.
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

  As built in step 5, no thread waits for a value at all, so no circle
  can close and no check is needed
  ([evaluation](../query/evaluation.md#the-turns-of-a-loop-on-several-threads)).
  The result of a `memo` function (the table of a key or of
  `xsl:number`) is computed at once by every turn that needs it and
  does not find it, two side by side if it comes to that, and the first
  one kept is everyone's: when computing it made no node and wrote
  nothing, nothing can tell which turn computed it. Only when it did
  make a node or write something does the turn wait, and then for the
  turns before it, not for a value: so that the result with its nodes
  and its messages is the one a single core would have computed, in the
  turn where it would have. A global variable is computed by the turn
  one core computes it in, and a later turn that needs it waits for the
  turns before it. What this gives up against a lock for each value: a
  table two turns need at the same moment is built twice, and a turn
  that waits, waits for every earlier turn and not only for the value.
  The maintainer chose to keep it so (27 Nov 2026); locks for each
  value can follow if a stylesheet is found that builds tables twice
  often.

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
   Done with step 5.
5. Loops are divided, behind a host option
   (`DynamicContext::cores`). Done for `for` loops over the value of a
   variable, which is how the XSLT processor writes
   `xsl:apply-templates` and `xsl:for-each`. Every test of the
   evaluator that compares two ways of running a query also compares
   one thread with two and four. The TEI Lite guidelines to HTML take
   5.6 s on one thread and 2.8 s on four on the machine that measured
   5.2 s and 2.3 s for the prototype on another day, with the same
   output. A tree that belongs to the whole run gets its place from the
   turn that computes it, which is the turn one core computes it in. A
   limit on memory is counted for each thread as one thread would count
   it, so the threads together can hold more than the limit, by up to
   the limit for each; the maintainer chose that (27 Nov 2026) over one
   count for all threads, which would never pass the limit but would
   let a query near it fail on four threads and pass on one.
6. The server setting and the request option with their caps, in every
   tool. The maintainer chose (27 Nov 2026) that a query uses the
   machine's cores, at most four, when nobody set a number
   (`urdr_xq_exec::default_cores`), over leaving it off until someone
   asks: a server setting and a request can lower it to one. In parts:
   1. What the default needs of the evaluator. Done: a host's count of
      threads over all its queries (`SharedCores`); threads share the
      filter indexes they build, without which one QT3 case took 4.4 s
      on four threads and 2.5 s on one; a loop's place is written out
      only when needed, which brings what one thread pays with the
      option on from 6% to 1.5% on a stylesheet of small templates and
      leaves queries that build no nodes in loops at nothing; the
      option in `TransformOptions`. With a build that forces the
      option, the QT3 and XSLT 3.0 suites pass the same cases on four
      threads as without, also with threads started for every loop,
      where one case (QT3 `app-Demos/raytracer`) runs out of the
      runner's ten seconds.
   2. The conformance runners take the default and a `--cores` option.
      Done: `--cores N` on the four runners (`0` turns the option off),
      and every report names the number.
   3. The engine and the server settings. Done: `QueryLimits::cores`
      (`None` is `default_cores()`), one count of threads for all the
      queries of an engine (`Engine::with_query_helper_threads`, one per
      core by default), and the server's `limits.query_cores` and
      `limits.query_helper_threads`. This is where the default reaches
      every query. What all queries can hold together grows from
      `running_queries` x `query_memory` to (`running_queries` +
      `query_helper_threads`) x `query_memory`, a quarter more with the
      default numbers, because the count of threads is one for the
      whole server. A streamed transformation, a transformation
      `fn:transform` starts and the key expressions of an index stay on
      one thread.
      Measured before it went in, on two machines of four cores: none
      of the ten comparison stylesheets is slower on two or on four
      threads than on one (five of them 1.1 to 2.2 times faster on
      four), nor are the loops over a collection of files in the XSLT
      suite. The cost is processor time: up to twice the processor
      seconds of one thread on four, which the one count of threads
      for the whole server keeps in check.
      From 28 Nov 2026 an administrator can set `query_cores` while the
      server runs, where the configuration names no number (decision
      `kept-limits`).
   4. The request option, in the protocol and every tool. Done:
      `cores` on `Execute` and `Transform` (protocol 1.16), `\cores N`
      in the shell, `cores` in the Rust and TypeScript clients and in
      the body of `POST /v1/query` and `POST /v1/transform`. 0 is the
      server's number. A request can ask for fewer threads, never for
      more: the server takes the smaller of the two numbers and does
      not refuse the larger, so a client written for a large machine
      runs on a small one. A request therefore cannot take threads the
      operator did not give. Studio offers it as a picker beside
      Timeout in the toolbar of a query and of a stylesheet (Auto, 1, 2
      or 4), kept with the tab; Martin chose that on 28 Nov 2026 over a
      line in the tab's menu and over one setting for all tabs.
