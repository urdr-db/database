# `fn:transform` works in the static expressions of a stylesheet

Taken on 26 Nov 2026, from the maintainer's answer on a decision card
("Support it", asked "Keep fn:transform switched off inside static
expressions of a stylesheet?").

- **Choice.** A static expression (`use-when`, a static variable or
  parameter, a shadow attribute) can call `fn:transform`. The
  transformation runs while the stylesheet is compiled, on the
  processor of the host that compiles it. A function it returns with
  raw delivery can be called by the static expressions that follow.
- **What the Recommendation says.** Section 9.7: the functions of a
  static expression are the core functions, and with XPath 3.1 those
  of Functions and Operators 3.1, where `fn:transform` is. The suite
  tests it (`transform-004`).
- **Who runs it.** The host gives the compiler a processor
  (`CompileOptions::static_host`, `TransformHost::static_transformer`).
  In the server it is the one that runs `fn:transform` in queries: the
  called stylesheet, its modules and the documents it names are read
  with the caller's permissions, and a stored stylesheet runs only if
  everyone who may change it holds every privilege of the caller
  (decision `fn-transform`). The transformation counts against the time
  and memory limits of the request that compiles the stylesheet, and a
  cancelled request stops it. A host that gives no processor leaves the
  function without one (`urdr:NIMP0001`), as in its queries; the
  offline transformer is such a host.
- **Not kept.** The compile cache knows a stylesheet by the texts of
  its modules (decision `stylesheet-cache`). What a transformation read
  is not among them, so a stylesheet whose static expressions ran one
  is compiled again for every run.
- **Functions.** The function a transformation returns belongs to that
  transformation's run, and can be called only while the run is there.
  The evaluator can keep a run that has ended (`evaluate_kept`,
  `KeptRun`; the maintainer chose "Keep the ended run in memory" on the
  evaluator's card the same day). A transformation with raw delivery
  whose result holds a function is kept by its caller: by the static
  expression that called `fn:transform`, and by a query or a running
  stylesheet that did, until it ends. The compiler keeps the runs of
  its static variables until the stylesheet is compiled, so a later
  static expression can call the function. Once the stylesheet is
  compiled the runs are gone, because a compiled stylesheet may run on
  any thread and a kept run may not leave its own: a static variable
  that holds such a function can be read at run time, but calling it
  there is `XPTY0004`, as for any function of a run that has ended.
- **How deep.** The stylesheet a static expression runs may have static
  expressions that run stylesheets. Eight may be nested; a ninth is
  `urdr:LIMT0002`. Without the limit a stylesheet that transforms
  itself in a static expression would use up the stack of the server.
- **What stays switched off.** `fn:load-xquery-module` in a static
  expression still answers `FOQM0006` (decision
  `stylesheet-query-modules`), and a static expression reads no
  document but the stylesheet's own modules.
- Rejected: keeping the function switched off (`FOXT0004`) and listing
  `transform-004` as a departure. It was the recommended option,
  because compiling a stylesheet then runs code; the maintainer chose
  to support the function.
