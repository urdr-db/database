# Changelog

Unreleased changes live as fragments in `changelog.d/` until the next release (see `changelog.d/README.md`).

<!-- releases below -->

## 0.7.2-alpha.1

- `ci`: publishing a GitHub release publishes its `urdr-client-VERSION.tgz` to npm, with npm's trusted
  publishing and no stored token (decision `npm-trusted-publishing`).
- `clients/typescript`: the npm package names `urdr-db/database` as its repository, as npm requires for
  trusted publishing.
- `docs`: refresh the user guide to `main` at `800c65b`: moving to 0.7.1, why one index check runs at
  a time and that query memory limits leave it out, and the 30 Dec benchmark (100 MB and 1 GB),
  comparison and QT3 runs.


## 0.7.1

- `docs`: the Studio guide covers renaming, hovers, argument hints and name
  checks in stylesheets, a project's own schemas and kept run settings,
  previews with the project's files and with allowed scripts, and the
  settings file's new name, `.urdr-studio.json`. The decision
  `preview-page` says when a preview may run scripts.
- `urdr-fulltext`: read postings faster. Unit numbers that stay (U-11) had made the slowest phrase
  and proximity searches about 10% slower at 100 MB; numbers of one byte, nearly all of them, are
  now read without a call, which makes these searches 10 to 15% faster than before U-11.
- CI: the nightly test coverage job writes its report again. It creates the
  folder for the report first, and frees disk space before the build.
- `urdr-engine`: one check of a database's indexes (`urdr check`) runs at a
  time on a server, and others wait for it. Many checks asked for together
  could use up the server's memory (security finding M13, #950).
- `docs`: refresh the user guide to `main` at `a4361c2`: more on moving to 0.7.0, when an update
  reads a whole document, the exit codes of `urdr check`, how fast small edits are, and the 29 Dec
  benchmark (100 MB and 1 GB), comparison and QT3 runs.
- `docs`: the Studio guide says how the offline and desktop apps work as an
  editor, with databases only once connected.
- `docs`: the Studio guide covers the element and attribute names suggested in
  a query's paths.
- `docs`: the Studio guide covers explanations, argument hints and renaming
  in queries.
- The Docker image carries Urðr Studio 0.9.0.
- `docs`: the Studio guide covers find and replace in every document of a
  collection.
- `docs`: the Studio guide covers the Search panel, which finds and replaces
  in a project, a folder, a database or a collection.
- `docs`: the Studio guide describes the new start screen and login, on one
  panel over the ink.
- `docs`: the Studio guide covers the Search page, comparing before a save
  replaces someone else's version, results as a table and as CSV, what a
  collection holds, and tagging names from a register.
- `docs`: the Docker image `ghcr.io/urdr-db/urdr` is public, so it can be pulled without a login.
- `docs`: `docs/server.md` shows how to build the Docker image from a release's Linux binary, without a Rust toolchain.


## 0.7.0

- `urdr-engine`, `urdr-xq-plan`: a query that looks at its context document
  only through paths an index answers (`//entry[@id = "e5"]`) reads only
  the parts it needs, for updates as well as searches (decision
  `context-reads`). In a 20 MB document a small
  edit takes 7 ms instead of 2 seconds, and the first search 26 ms instead
  of 380.
- `urdr-catalog`, `urdr-engine`, `urdr-nodestore`: a document an update
  query edits keeps its ID and gets a new version number beside it, the
  first step towards fast small edits to large documents (U-07, #633,
  decision `document-versions`). Version tokens work as before.
- `urdr-engine`: the data format is now version 2. Stop the server and run
  `urdr upgrade` once, or start it with `urdr serve --upgrade`; each
  database is backed up first. A backup made by an older build is brought
  up to date when it is restored.
- `urdr-engine`, `urdr-catalog`, `urdr-index`, `urdr-nodestore`: an update
  query that finds its nodes by an index reads only those nodes, the
  elements above them and their neighbours, not the whole document (U-10,
  #633, decision `edit-reads`). Changing one entry of a 20 MB document
  takes about 5 ms, where it took 2 s.
- `urdr-catalog`, `urdr-engine`, `urdr-protocol`, `urdr-server`,
  `urdr-client`, `urdr-shell`: `urdr check DB` and `\check DB` compare every
  index of a database with its documents and list what does not match,
  beside other work and without changing anything (protocol 1.21,
  `CheckIndexes`; decision `index-check`, U-09, #633). The TypeScript client
  has `checkIndexes`.
- `urdr-catalog`: a full-text or range index declared just after a document
  of more than 16 MB was stored no longer gets that document's entries
  twice, and none stay behind when the document is deleted.
- `urdr-engine`: an update query that would leave a stored document without
  exactly one root element, or with text beside it, fails with
  `urdr:DOC0001` and changes nothing (decision `one-root`). It used to save
  a document that no XML parser reads.
- `urdr-nodestore`, `urdr-index`, `urdr-catalog`: an update query writes
  only the parts of a document it changed, and only the index entries the
  change touches, instead of storing the document again (U-08, #633,
  decision `partial-writes`).
- `urdr-bufmgr`, `urdr-txn`: `BTree::before` and `VTree::before` find the
  last record before a key.
- `urdr-xq-update`: checking that a query changes no node twice no longer
  takes time that grows with the square of the number of changes; a change
  to all 133,000 entries of a document took 45 s, now 4 s (#633).
- `urdr-engine`: fix wrong answers of a path from the root (`//k`) asked
  inside an entry that an index found in another path, as in
  `doc("d/c/x")//e[@id = "5"]/count(//k)`. It saw only that entry, not the
  whole document (decision `partial-reads`). The same for `xpath:evaluate`
  and the `validate:` functions given such an entry.
- `urdr-bufmgr`: a write whose index page another task split first no
  longer fails with "page is full with fewer than two entries", and
  allocating or freeing a page no longer fails while another task loads
  the page that had its number before. The server runs one job at a time
  for each database, so it could not meet these (P0-18, P0-18b).
- `urdr-nodestore`: new tests store every document of the W3C XML
  conformance suite and read it back, and run several writers and readers
  at once in the crash simulator (P1-12, #634).
- `urdr-sim`: a task that keeps yielding no longer holds up timers, so
  tasks waiting for the simulated disk go on beside it (P0-04).
- `urdr-fulltext`, `urdr-catalog`: an update query changes only the
  full-text entries of the units it touches, also when it adds or deletes
  units (U-11, #633, decision `unit-numbers`). Adding an entry to a 20 MB
  document with a full-text index takes about 5 ms, where it took 4 s.
  Full-text indexes are rebuilt once when a database is first opened.
- `urdr-xq-exec`, `urdr-engine`: a relative location hint of
  `fn:load-xquery-module` resolves against the module that makes the call,
  as in `import module`, and no longer against the query's context
  document. In the query itself, `declare base-uri` now counts too (#646).
- `urdr-xq-exec`: test and document that `invoke updating` may call a
  function that is not updating, as XQuery Update 3.0 allows (#647).
- `docs`: refresh the user guide to `main` at `4d16558`: what a crash during a compaction leaves
  behind, also when the data directory is moved afterwards, and the late QT3 run of 28 Dec.
- Docker: `docker-compose.yml` uses the image at its new address, `ghcr.io/urdr-db/urdr`. It still named the old address, where no release after 0.5.2 arrives, so `docker compose pull` found no updates. If you copied the file, change the address in your copy too.
- `urdr-engine`: a query that can no longer read a document it holds, for
  example because its database was dropped, no longer writes files with
  `file:write` and its relatives before it ends with the error. Such a file
  lacked the documents that could not be read, and replaced what was there.
- `urdr-txn`: a database folder that is moved or copied after a crash in the
  last moment of a compaction opens again. The compacted copy is now looked
  for inside the folder; before, it was looked for at the folder's old path,
  after the old log had been deleted. If the copy is missing, opening the
  database fails and changes nothing.
- `docs`: refresh the user guide to `main` at `875ec1c`: a query that lost a document it held
  changes no more files, and the QT3 run of 28 Dec.
- `docs`: refresh the user guide to `main` at `b12046f`: what to know when moving to 0.6.0, the
  check that notices a login whose tie to the connection was removed, how much log a restart may
  have to replay, the cost of opening a connection, faster streamed transformations, and the 25 Dec
  benchmark (100 MB and 1 GB), comparison and QT3 runs.
- `docs`: the guide says where Studio 0.8.0 checks the indexes of a database.
- `docker`: the image with Studio carries Urðr Studio 0.8.0, which can check the indexes of a database.
- `docs`: release notes for 0.7.0, what to know when moving to it, and 0.7 as the release line that gets security fixes.
- `urdr-xml-parse`: streams, other encodings and entity text are cut by our own tokenizer in a sliding window instead of by `quick-xml`; reading the 100 MB XMark document as a stream into events takes 35% less time, and from memory with a `Handler` 12% less (decision `own-xml-tokenizer`).
- `urdr-xslt`: a streamed transformation reads text and end tags without copying them, a third faster on a copy of XMark; a comment before the document type declaration no longer hides the declaration's element content and unparsed entities from it.


## 0.6.0

- `release`: macOS releases build only the Apple silicon binary (`urdr-VERSION-aarch64-apple-darwin.tar.gz`); the Intel build is dropped (decision `macos-apple-silicon-only`).
- `docs`: refresh the user guide to `main` at `17c238b`: Urðr Studio and its desktop installers
  now come from urdr-db/studio releases with their own versions, macOS archives and the desktop
  `.dmg` are for Apple silicon only, the release SBOMs no longer include Studio, links and image
  names moved to urdr-db/database and `ghcr.io/urdr-db/urdr`, and the 30 Nov QT3 pass rates.
- `docs`: refresh the user guide to `main` at `47b7fc8`: the Docker image with Studio now
  carries Urðr Studio 0.6.1, the production guide says where to report flaws in Studio and the
  VS Code extension, and the 1 Dec QT3 run is listed (same pass rates).
- `Cargo.lock`: move `sha2` from the yanked 0.11.2 to 0.11.3, so the licenses and advisories check passes again.
- Documentation: the monitoring guide says that Studio shows the server's health and when Home warns of it.
- `urdr-protocol`, `urdr-server`, `urdr-shell`, TypeScript client: administrators can read the server's health with `ReadMetrics` (protocol 1.20): the free space and size of the disks with the databases and the backups, the size of each database's log, whether each database takes changes, and, on Linux, the memory in use. The shell shows them with `\metrics`, and the TypeScript client gives them in `readMetrics()` (decision `server-metrics`).
- `urdr-server`: on the metrics page, `urdr_database_writable` names each database as the other metrics do, by its folder.
- `urdr-server`: the metrics no longer list the server's own folders, such as `#settings`, as databases.
- CI: **Attribution** pins `actions/checkout` to the same commit as every other workflow (v7.0.1), instead of the movable `v4` tag.
- `urdr-engine`, `urdr-server`: a backup carries checksums of its files. A restore refuses a damaged backup, an upload one that changed on the way, and the new command `urdr verify-backups` checks every backup, also while the server runs. Older backups restore as before.
- CI: the workflows install Rust with the runner's own rustup, from the version in `rust-toolchain.toml`, instead of an outside action named by a movable tag. The lint job fails if any outside action is not named by its full commit.
- `urdr-wal`, `urdr-txn`, `urdr-engine`: a database whose disk was full takes changes again once there is room, without a restart. The server's log now says when a disk is full or fails, and how much space is needed. A database whose thread ended, or that could not be opened, is opened again by a later request.
- `urdr-server`: the metrics page for Prometheus also gives the free space and size of the disks with the databases and the backups, the size of each database's log, whether each database takes changes, and, on Linux, the memory the server uses.
- `urdr-engine`, `urdr-catalog`, `urdr-server`: 256 MiB of the disk are kept free (`[storage] disk_reserve`, `--disk-reserve`; 0 for none). While less is free, requests that add data fail with `urdr:STOR0001`, and reading, deleting and compacting go on, so there is always a way to make room. The indexes of a bulk import wait until there is room for them, also when a database opens. Backups and compactions stop before they fill the disk, and a disk that is getting full gets checkpoints sooner (decision `disk-reserve`).
- Docker: the images are built on `gcr.io/distroless/static-debian13` instead of `static-debian12`, which has had no updates since August 2026. A scan with Trivy found four Debian updates missing in the old base (trusted certificates and time zones) and none in the new one.
- `urdr-engine`, `urdr-server`: a data directory is locked while a server or `urdr upgrade` uses it, and a second one is refused before it opens a database. Before, `urdr serve` started twice on one data directory changed the databases of the running server even when it then stopped with "address already in use", and a database could fail to open after the next crash.
- Releases: Trivy scans both Docker images for known weaknesses before anything is published, and a serious one with a fix stops the release (`scripts/scan-image.py`, decision `image-scan`).
- `urdr-server`: the released programs carry the list of the crates they are built from (`cargo auditable`), so tools such as Trivy and `cargo audit bin` can check an installed `urdr`.
- `urdr-wal`: a log segment that is damaged at its start, cut short or missing no longer passes for the end of the log. Recovery used to drop every later commit without an error; it now refuses to open the database, as it does for a damaged record. Recovery also writes and syncs the end of the log again before it counts it as durable, so a power cut right after a restart cannot take back what the restart found.
- `urdr-security`, `urdr-client`, TypeScript client: a login over TLS that is not offered channel binding now says that the client supports it, so the server refuses the login if somebody in between removed the offer.
- `urdr-security`: a login with a name that no user has can no longer be told apart by its iteration count or salt length when some users have credentials with other numbers than the default.
- Dependencies: move pin-project-lite off the yanked 0.2.17 to 0.2.19, so `cargo deny check` passes again (monthly security sweep, 7 Dec).
- `urdr-http-api`, `urdr-server`: a query or transformation sent over HTTP stops when its client closes the connection; it used to run on until its time limit. A server that is stopped cancels the queries that run instead of waiting for them, so `docker stop` no longer has to kill it.
- `urdr-engine`: creating, restoring or dropping a database no longer holds up the requests to every other database until it is done; only its own name is kept meanwhile. Restoring a large backup used to freeze the whole server for as long as the copy took.
- `urdr-server`, `urdr-client`: TLS uses `aws-lc-rs` instead of `ring`. Connections with current browsers, the `urdr` shell and the Rust client now agree on their key in a way designed to withstand future quantum computers (`X25519MLKEM768`), and open faster; older clients connect as before (decision `tls-library`).
- `deps`: the monthly minor and patch updates of the Rust crates, with rustls 0.23.49.
- `urdr-engine`, `urdr-server`: a database that cannot be opened no longer keeps the server from starting. The others work as usual, the log says what is wrong, requests to it answer `urdr:STOR0001`, and an administrator can drop it and restore a backup in its place.
- `urdr-engine`, `urdr-server`: three tests of the disk reserve, the metrics page and the scheduled backups pass on Windows again, where the system also gives the free space for a folder that does not exist. Nothing changes in the server.
- CI: `attribution.yml` fails a pull request whose commits are authored as Claude or carry a Claude co-author or session trailer, or whose description has a Claude Code footer or session link (`docs/ci.md`).
- `testdata`: the fixtures README records that the Haller fixture may be published in this public repository.
- `docs`: add a cybersecurity risk assessment and a voluntary Cyber
  Resilience Act self-assessment (`docs/security/`), a procedure for
  starting over with a clean server in the production guide, and point
  `SECURITY.md` at urdr-db/database, with Studio's flaws reported in
  urdr-db/studio (decision `security-policy`).
- `docs`: refresh the user guide to `main` at `4e768cb`: the Rust client's `timeout` covers only
  connecting and logging in, when compaction waits or is refused, which queries still read a whole
  collection first, measured memory of whole-collection queries, and the 22 Dec QT3 run (same pass
  rates).
- `docs`: refresh the user guide to `main` at `3fcc8e4`: what to do when a database cannot be opened
  or its disk fails, that closing an HTTP connection stops its query, what waits for a running
  backup, all `urdr` commands in the getting-started list, and the 23 Dec benchmark, comparison and
  QT3 runs.
- `docs`: release notes for 0.6.0, and 0.6 as the release line that gets security fixes.
- `docker`: the image with Studio carries Urðr Studio 0.7.0, which shows the server's health.
- `fuzz`: the login fuzz target builds again after the change to the login exchange, and now takes its made-up credentials for unknown names from the same code as the server.
- `deps`: move serde, serde_core and serde_derive off the yanked 1.0.229 to 1.0.230, so `cargo deny check` passes again.
- `urdr-engine`, `urdr-bufmgr`, `urdr-txn`, `urdr-io`, `urdr-storage-api`,
  `urdr-storage-page`: requests go on while a checkpoint is written. Beside
  three clients saving 171 KB documents without a break into a 1 GB
  database, every request waited 0.8 s for each one, every two seconds. That
  pause is gone, and such clients save about 30% more documents. A restart
  after a crash can take longer, because up to 768 MB of log are read
  instead of 256 MB (decision `checkpoints-beside-jobs`).
- `urdr-engine`: a compaction that cannot follow the changes made meanwhile
  slows them down until it has ended.
- `urdr-engine`, `urdr-txn`: old versions of changed records are collected
  a piece at a time between requests, not all at once at a checkpoint.
  After a backup beside heavy saving, collecting them had blocked every
  request of that database for 111 seconds in a test. A backup beside heavy
  saving also gets about a fifth of the database's time now, not just 2 ms
  between other requests (decision `copy-in-pieces`).
- `urdr-engine`, `urdr-xq-exec`: a query that has to read a whole
  collection reads one document at a time and lets go of each before the
  next, instead of holding the collection in memory until it ends. It
  gives the same answer; collections larger than the query memory limit
  can now be queried. Compaction waits for such queries (decision
  `collection-pieces`).
- `urdr-engine`, `urdr-txn`, `urdr-bufmgr`: a backup no longer makes other
  requests wait. It copies the database a piece at a time, as it was when
  the backup began, while reads and writes go on. On a 1 GB dictionary the
  longest wait during a backup fell from 56 s to 35 ms, and the backup
  itself takes 24 s instead of 56 s. A backup no longer fails while a
  transaction is open. Index builds and compactions wait for a running
  backup (decision `copy-in-pieces`).
- `urdr-engine`: a query that has to hold more documents of a collection
  than its memory limit has room for, such as a sort over a large
  collection, puts documents back and reads them again when it needs
  them. It gets slower and no longer fails with `urdr:LIMT0001`. The
  documents count at the size of their trees, toward the memory of all
  queries too (decision `documents-put-back`).
- `urdr-engine`, `urdr-txn`, `urdr-catalog`, `urdr-bufmgr`: reads and writes go on during a
  compaction. It copies the database a piece at a time, adds what changes
  meanwhile, and replaces the files at a quiet moment. On a 1 GB
  dictionary the longest wait fell from 52 s to 0.65 s, and the
  compaction takes 47 s instead of 70 s. If open transactions or long reads leave no
  quiet moment for ten minutes, it gives up and leaves the database as it
  was (decision `online-compaction`).
- `urdr-server`: stopping the server ends running backups and compactions
  instead of waiting for them.
- `urdr-client`: a request may now take as long as the server needs. The
  client gave up when the server was silent for 30 seconds, so
  `urdr import` of 1 GB, `\backup` and long queries reported "no answer
  within 30 s" although the server finished the work. The limit now covers
  connecting and logging in only, as in the TypeScript client; a server that
  vanished is noticed by TCP keep-alive probes.
- `deps`: serde_json 1.0.157, for RUSTSEC-2026-0649 and RUSTSEC-2026-0650.
- `docker`: the image with Studio carries Urðr Studio 0.6.1 (the hover card line fix and dependency updates).


## 0.5.3

- `release`: Urðr Studio, its offline app and its desktop app moved to their own repository, urdr-db/studio, with their own version numbers (decision `studio-repository`). Releases here no longer carry Studio zips or desktop installers; the Docker image with Studio carries the Studio release named in `studio.lock`, downloaded and checked by `scripts/fetch-studio.sh`.


## 0.5.2

- `urdr-engine`: the test of queries sharing the memory budget no longer counts on one of eight queries running at once to finish; under decision `query-memory-budget` all of them may be refused, and the test now checks that a refused query runs when sent again.
- `docs`: release notes for 0.5.2.
- Studio: the query editor shows the engine's error messages as they are, now that they say how to fix the problem; Studio no longer appends its own older sentence for `=` instead of `:=`, an undeclared variable or an unknown function, which repeated the advice.
- `urdr-xq-analyze`, `urdr-xq-syntax`, `urdr-xslt`: clearer static error messages for queries and stylesheets. They name functions and types as written (`concat()`, not `Q{http://www.w3.org/2005/xpath-functions}concat`), say how many arguments a function takes, suggest the likely name for a misspelt function, type, variable, prefix or keyword ("Did you mean substring-before()?"), say where to declare an undeclared prefix (with the usual URI for `tei`, `xlink`, `mods` and others), point to the bracket that is never closed, and add a fix for `=` instead of `:=`, a missing `else` and a trailing comma. In a stylesheet the advice names XSLT's declarations, a misspelt XSLT element, attribute or template name gets a "did you mean", an instruction at the top level or a declaration inside a template says where it belongs, an XPath expression's error no longer speaks of a "query", and a module that is not well-formed XML has a line and column. The codes are unchanged.
- Studio: a long query result, such as whole documents from a full-text
  search over a collection, no longer freezes the workbench. Each item is
  coloured once instead of on every redraw, and a long item shows its first
  5,000 characters until you pick **Show all**.
- `clients/studio`: problem popups in the editors (a lint dot in the gutter, or any marked text) now use the same card as the hover hints: a tinted block with the message, its kind, and up to three quick fixes as "Use `cs`" buttons with "+N more", in place of a full-width bar of dark buttons.
- `ci`: the nightly and weekly runs (fuzzing, coverage, crash simulations,
  benchmarks, the 1 GB dictionary run and the BaseX/eXist-db comparison) no
  longer run on a schedule; start them by hand from the Actions tab. The
  security advisories check moved to its own `security.yml`, also on
  demand; Dependabot security alerts cover new advisories in between. `docs/releasing.md` now lists the long runs to start
  by hand before each release.


## 0.5.1

- CI: remove the 1.6 GB test archive once every test part has passed, and add a Remove old artifacts workflow, run by hand, for when Actions storage is full.
- CI: **Remove old artifacts** says how many artifacts it will remove and reports every hundred, and may run for 90 minutes; a first run over some 2,000 artifacts hit its 30-minute limit.
- CI: an existing release can be rebuilt from `main` without a new version. **Release** with `rebuild` set to its tag replaces the ticked parts on the release and on GHCR and moves the tag; **Desktop app** run by hand with a `tag` replaces the installers.
- `urdr-engine`: the file and folder tests build Windows paths and `file:` URIs without the `\\?\` prefix, so they pass on Windows.
- `urdr-xq-exec`: on Windows a folder collection's URIs no longer get a fourth `/` for a path without a drive letter. The macOS and Windows release tests now report every failing test, not only the first failing crate.
- `urdr-engine`: the idle-transaction test leaves its steps a wider margin under the timeout, so a loaded macOS runner no longer fails it.
- `urdr-server`: the startup test waits for the metrics line before it reads the server log, which Windows sometimes had not written yet.
- `urdr-xq-exec`, `urdr-xslt`: the tests that check a loop's turns reach other threads give a helper thread a moment to start, so they pass on a busy Windows runner (#864).
- `urdr-compare`: `urdr-xslt-run` reads a `file:` URI such as
  `file:///C:/x/d.xml` as the Windows path `C:/x/d.xml`, with
  `urdr_qt3_runner::urdr::uri_path`, now public. It took it as `/C:/x/d.xml`,
  which Windows cannot open, so every document failed with `FODC0002` and three
  `xslt_run` tests failed in the 0.5.0 release run on Windows.
- Studio: the attribute and element hover card shows a problem marked
  there at its top, with its quick fixes as buttons, and folds the schema's
  values or contents below until asked for; values are sorted in even
  columns. Applying a quick fix no longer scrolls the editor to the cursor.
- `urdr-xml-validate`: Schematron skips a rule whose context names elements or attributes the document does not use, instead of walking the whole document for it. A `tei_all.rng` check of a 5 MB TEI document takes 1.3 s instead of 2.05 s natively, and 2.7 s instead of 4.0 s in Studio's browser validator; the report is unchanged.
- `studio`: large documents no longer freeze the editor after each pause in typing. Schema problems are placed in one pass over the text, quick fixes read the text once per check instead of once per problem, and suggestions in texts over 256 kB reuse the names read in the last 3 seconds instead of rereading the whole text on every key. At 5 MB with 31 schema problems, the freeze after a pause drops from 4.3 s to about 0.4 s. The well-formedness and reference checks after each pause now run in a worker with Urdr's own XML parser, so a valid 5 MB document no longer freezes the editor at all; a well-formedness message now reads as the server's parser words it.
- `urdr-xml-validate`: Schematron works out a node's location only when a rule reports on it, so checking grows with a document's size rather than its square: tei_all on 5 MB of TEI with thousands of sibling elements takes 0.84 s instead of 2.7 s natively (SA-12).
- `urdr-validate-wasm`: the crates a check spends its time in are built for speed in Studio's validator module: with the change above, tei_all on 5 MB of TEI takes 1.4 s instead of 10.6 s in the browser. The module is 3.3 MiB compressed instead of 2.8 MiB; its budget is now 3.5 MiB.
- `urdr-server`: Studio served by the server may compile its own WebAssembly
  module again: its content security policy now allows `'wasm-unsafe-eval'`
  (WebAssembly only, not `eval`), so Evaluate XPath in the Found panel, offline
  checks and offline transforms no longer fail in the browser.
- `urdr-security`: a folder opened for writing that holds the server's own
  data or security directory no longer lets a query delete, move or replace
  that directory or a folder holding it (weekly security review, 30 Nov).
- `studio`: the start screen matches its design boards more closely. The
  projects and saved servers show as filled cards, the picked server
  tinted, with a dot for whether each answers; the folded projects and
  login are filled bars with a summary; and the offline app's column starts
  at the top, with the folded login at its foot. A right-click forgets a
  listed server, as on the tabs.
- `ci`: every release carries CycloneDX SBOMs of the server, the npm package
  and Urðr Studio, and the workflows name other repositories' actions by
  commit hash instead of a movable tag (decision `release-sboms`).
- `docs`: add `SECURITY.md`, the coordinated disclosure policy: private reports
  through GitHub, a reply within 7 days, disclosure with the fix or after 90
  days, security patch releases for the latest 0.x line, and GitHub Security
  Advisories for fixed flaws that reached a release (decision `security-policy`).
- `docs`: the production guide says Urdr does not encrypt stored files and
  explains keeping the data directory, backups and exports on encrypted
  storage, and removing a server's data for good (decision `data-at-rest`).
- `clients/desktop`: the desktop app downloads schemas a document names on
  the web, such as TEI's `tei_all.xsd`, itself; its window may not, so they
  were never found there.
- `clients/studio`: say once why a schema could not be read, instead of
  repeating "was not found" for each place a document names it.
- `urdr-studio`: a click in an editor places the cursor where the mouse is
  let go again. In the desktop app on a Mac, a click just after scrolling a
  newly opened file could select from a line higher up to the clicked one.
- `docs`: plain-words release notes for 0.5.1 in `docs/releases/0.5.1.md`.
- Studio: a hover card no longer jumps to the other side of the line
  and closes when "Show all allowed values" or "+N more" makes it
  taller; it stays where it is, under the pointer, and scrolls if it
  must.
- Studio: a hover card in the query or document editor stays open while
  the pointer moves towards it (a cone from the pointer to the card, with
  a 300 ms grace when the pointer stops short), so a card that opens away
  from the pointer can be reached.
- `urdr-studio-desktop`: connect through SSH (ST-15 part 3): a "Connect through SSH"
  switch in the connect form runs the system's `ssh -W` with the user's own config,
  agent and `known_hosts`, asks about unknown host keys in a system dialog, and never
  asks for or keeps an SSH passphrase or password.
- `urdr-studio`: the offline and desktop start screen drops New query and New stylesheet
  and keeps Start without a server, centred under the projects.
- `docs`: refresh the user guide to `main` at `381a044`: the 29 Nov nightly and weekly 1 GB
  dictionary benchmarks (1 GB at 3.02×, loaded in 3.1 minutes instead of 68, peak memory under
  the 2 GB target), the 29 Nov QT3 pass rates, `urdr:LIMT0005` with `is_server_busy` and
  `isServerBusy` in the error pages, the `-headless` Docker image, the desktop app's installers
  on each release, and that XInclude is not processed.
- `urdr-studio`: resizing the document preview in Browse no longer lags on a
  large document. The coloured source is made once, not on every move of
  the splitter, and the browser lays out only the part in sight (ST-04).
- `docs`: refresh the user guide to `main` at `4ea8c0a`: the 30 Nov nightly dictionary
  benchmark (3.24×, same sizes; lookups slower and compaction and storing a file faster,
  both from the runner's CPU), the 29 Nov QT3 pass rates, security fixes, advisories,
  reporting a flaw and the release SBOMs in the production guide, and the larger, faster
  validator in Studio.
- Release: each release also pushes a Docker image without Urðr Studio, tagged `VERSION-headless` (and `headless`), beside the image with Studio; the Dockerfile builds it with `--target headless`.
- `studio`: the query editor now takes 70% of the page's height by default, leaving the rest to results, problems and the other views below, and follows the window until its splitter is dragged. A dragged height is still kept between visits; a double-click on the splitter goes back to the default.
- Studio: the end-to-end test of Studio served by the server now runs
  Evaluate XPath, so a content security policy that blocks Studio's
  WebAssembly fails it.


## 0.5.0

- Highlights of 0.5.0, in plain words (the full notes are in `docs/releases/0.5.0.md`):
  queries and stylesheets use up to four cores by default and read large
  documents in parallel; `fn:distinct-values` is much faster on long lists;
  `urdr export` and Studio's Export buttons write a database out with its
  index settings, and import brings it back as it was; the server can back
  itself up on a schedule, and administrators can download a backup and
  upload it again (protocol 1.19); Studio's editor checks queries and
  stylesheets offline, explains elements from their schema, and uses TEI ODD
  customisations, as the VS Code extension does, and suggests XSLT,
  TEI and HTML names while you write a stylesheet; the TEI's `tei_all.xsd`
  loads in Studio; XSLT 3.0 passes 11,803 of
  the 11,840 W3C tests; a folder can be read as a collection; `exsl:document`
  works; queries count XML at its real size in memory and share one
  memory budget, answering "server busy" (`urdr:LIMT0005`) instead of
  running the server out of memory; a rare wrong error in full-text searches
  during writes is fixed; and the Studio desktop app is attached to the release.
- Releases: `scripts/sign-macos.sh TAG` signs and notarizes a release's macOS
  `urdr` binaries and the Urðr Studio desktop app on the maintainer's Mac,
  then uploads them with an updated `SHA256SUMS`; no Apple secrets in CI
  (`docs/releasing.md`, "Signing the macOS files").
- `docs`: a user guide for scripts that use the HTTP API from Python, R
  or `curl` (`docs/guide/http/`): certificates and token logins, a small
  Python helper, queries and answer formats, documents with `ETag` and
  `If-Match`, transactions, errors and retries, and a complete example
  script. The raw-output examples in "Your first database" and the HTTP
  API reference now declare the `output` prefix, without which the
  query fails with `err:XPST0081`.
- `docs`: add the guide page "Coming from eXist-db or BaseX": paths,
  extension modules, XQuery Update instead of eXist-db's update syntax,
  full text, indexes, users, and moving data with `urdr import`.
- `docs`: a user guide for building an app on the Rust client
  (`docs/guide/rust/`): connecting, queries, XSLT, documents and
  transactions, errors, a complete command-line example and a reference
  of every method. "What works today" now shows that the Rust client
  reads metrics and manages backups, and the TypeScript reference says
  that restoring and deleting backups need the `admin` role.
- `docs`: the 0.5.0 release notes explain the shared query memory budget,
  `urdr:LIMT0005` and the new memory defaults, and the full-text race fix.
- `urdr-engine`: an open transaction is idle from the end of its last step,
  not its start, and a step that reached the database's thread runs before
  the thread looks for idle transactions again. A slow step, such as a store
  on macOS where syncing to disk is slow, could make the next step find its
  transaction rolled back (`urdr:TXN0003`) although it came within the idle
  timeout; the 0.5.0 release run's `an_idle_transaction_is_rolled_back` test
  failed that way on macOS.
- Release workflow: macOS is tested and built by the new **Release (macOS)**
  workflow, as Windows is by **Release (Windows)**. A macOS failure no longer
  stops the release: the macOS binaries are left out, the draft says they are
  pending, and **Release (macOS)** started by hand with the tag adds them once
  they pass. Started with no tag, it only runs the macOS tests.
- `urdr-compare`: `urdr-xslt-run` finds the files under its root when the root
  is reached through a symbolic link, such as macOS's temporary folder
  (`/var` is `/private/var`). It refused every document there with
  `FODC0002`, which failed three `xslt_run` tests in the 0.5.0 release run on
  macOS.
- `docs`: the 0.5.0 release notes mention Studio's XSLT suggestions and the
  `tei_all.xsd` fix.
- Release workflow: the desktop app's installers for macOS (`.dmg`), Windows
  (`.exe`, `.msi`) and Linux (`.AppImage`, `.deb`, `.rpm`) are attached to the
  GitHub release of their tag under plain names, with their checksums added to
  `SHA256SUMS`, instead of staying only as 14-day workflow artifacts. A
  release's notes start with `docs/releases/VERSION.md` when that file exists.
- `clients/studio`: publish a project folder, or the whole project, to a
  collection with one click (MOD-03, decision `module-imports`). Studio
  lists the new and changed files and any conflicts first, stores each
  with `create` mode or the version its last publish left, and leaves a
  document someone else changed alone unless you choose to replace it.
  The mapping is kept with the project and in `.urdr-project.json`, so it
  survives export, import and opening the folder again.
- `urdr-engine`: a runtime error raised in an imported module's code names the module's place, line and column; `fn:static-base-uri()` and relative `fn:doc` URIs in a module use the module's place (MOD-04).
- `urdr-engine`: stored XSLT stylesheets, their imported and included modules and their packages run only if everyone who may change them holds all of the caller's privileges, as for library modules (MOD-04, decision `module-imports`).
- `urdr-xq-plan`, `urdr-xq-exec`: `LowerOptions::places`, `ModulePlace`, `module_places` and `DynamicError::module` carry where library code came from into the plan and its errors (MOD-04).
- `urdr-engine`: `import module ... at "/database/path"` loads XQuery library modules stored in a database, with relative locations inside modules, `declare base-uri` or the context document for relative locations in a query, and the same modules for `fn:load-xquery-module`. A module loads only with `read` on it and if everyone who may write to its collection holds all of the caller's privileges; compiled queries that import modules are kept and checked against each module's stamp (MOD-01, decision `module-imports`).
- `urdr-security`: `AccessControl::writers_lacking` lists the users who may write to a collection without holding all of a given user's privileges (MOD-01).
- `urdr-xq-analyze`: `ModuleResolver::library` hands the host each import's base URI and takes modules with their places; errors inside a placed module name its place, line and column and the import that led there (MOD-01).
- `docs`: the migration guide explains importing stored modules from eXist-db and BaseX applications in place of the gap it listed (MOD-02).
- Release workflow: a Windows build or test failure no longer stops a release. Linux, macOS, Docker, npm and Studio are published, the draft release says the Windows binary is pending, and the new *Release (Windows)* workflow adds it to the release later, from the tag or a later commit with the same version (decision `release-windows-later`).
- Release workflow: a published release starts the desktop app's build for its tag, which a tag made by the workflow did not do by itself.
- CI: Windows jobs leave the build folders out of Microsoft Defender's scans and link with rust-lld, to make Windows tests and builds faster.
- Desktop app: on Linux the app and its packages are named "Urdr Studio" and `urdr-studio`, since the RPM packager refused "urðr-studio" and the Linux installers of 0.4.0 failed to build; macOS and Windows keep "Urðr Studio".
- Studio: stylesheet tabs suggest the `xsl:` elements, attributes and
  values of the XSLT 3.0 schema, and the elements of the TEI or HTML the
  stylesheet writes, from schemas that now ship with Studio
  (`public/schemas`), picked by the namespaces it writes in. In the
  attributes that hold XPath and in attribute value templates, they
  suggest XPath's and XSLT's functions, the stylesheet's own, and the
  variables and parameters in scope; after `call-template name="` the
  named templates, after `mode="` the modes. No server needed.
- `studio`: icons in a highlighted menu item or list option stay visible. The new tab (+) menu's kind icons and the project switcher's project marks turned the colour of the highlight under the pointer; they now turn white with the item's text, in both themes.
- `docs`: add "Urdr behind your own application" to the production guide:
  a Compose setup with Caddy in front of an application, Urdr on a private
  network, and how the application trusts Urdr's self-signed certificate, and
  how Studio reaches a server that is not on the internet.
- `urdr-xq-exec`: the EXPath File Module's reading functions (`file:exists`, `file:list`, `file:read-text`, `file:read-binary`, the path functions and their relatives), with the prefix `file` predeclared, in folders the server opens and for users with the `files` grant; errors carry the module's own codes, such as `file:not-found` (P1-21).
- `urdr-security`: `--allow-folder-write` (`write_folders` under `[sandbox]`) opens a folder for writing; folders opened with `--allow-folder` stay read-only. The EXPath File functions that write (`file:write`, `file:append`, their text and binary forms, `file:create-dir`, `file:copy`, `file:move`, `file:delete`) work there for users with the `files` grant, at once as the query runs, without following links out of the folder (P1-21).
- `urdr-engine`: queries fetch `https:` documents from the hosts the server
  opens with `--allow-host`, for users with the `network` grant:
  `fn:doc`, `fn:unparsed-text` and `fn:json-doc`, every redirect and every
  resolved address checked again. Plain `http:` and internal addresses
  only for a host the server names exactly (P1-21).
- `urdr-security`: `Sandbox::url` checks a query's fetch address; host
  patterns written `http://name[:PORT]` also allow plain `http:` (P1-21).
- `urdr-security`: `Sandbox::open_file` opens a file from the allowed
  folder down without following any symbolic link, so a link swapped in
  after the check cannot lead out of it (P1-21).
- `urdr-engine`: files queries read count toward the query's memory limit
  together with everything else it holds, not only one at a time (P1-21).
- `urdr-engine`: administrators open hosts and folders to queries while the server runs, and the server keeps them: hosts freely, folders only under a folder root of the configuration (`--allow-folder-root`, `folder_roots` under `[sandbox]`). Protocol 1.15 adds `ManageSandbox` and `SandboxState`, which list what is open (each user sees what their `files` and `network` grants cover) and open or close folders and hosts; the shell has `\sandbox`, `\open-folder`, `\close-folder`, `\open-host` and `\close-host`, the Rust client `list_sandbox`, `open_folder` and their relatives, and the TypeScript client `listSandbox`, `openFolder` and theirs (P1-21).
- `studio`: **Settings › Folders and hosts** shows administrators the folders and hosts queries may reach, and lets them open a folder under the server's folder root (read only, or for writing too), open a host, switch a folder between read only and writing, and close what Studio opened; those of the server's configuration are listed as fixed (P1-21).
- `urdr-engine`: queries read files in the folders the server opens with
  `--allow-folder`, for users with the `files` grant: `fn:doc`,
  `fn:doc-available`, `fn:unparsed-text`, `fn:unparsed-text-lines`,
  `fn:unparsed-text-available` and `fn:json-doc` on `file:` URIs, in
  queries and stylesheets (P1-21).
- `urdr-engine`: `fn:doc` and `fn:doc-available` read a stored document
  named by an address the query or stylesheet computes when it is first
  asked for, with the user's permissions and in the snapshot of the
  documents read before the run, instead of failing with `FODC0002`; the
  parameters of a transformation name documents as external variables do.
  The TEI stylesheets now run on stored documents (decision `late-reads`).
- `urdr-xslt`: `document()` with a literal address, alone or against
  `document('')`, is resolved against its module when compiling, so hosts
  read it before the run.
- `urdr-engine`: XML a query parses now counts against its memory limit at the real size of its tree, about four to six times its text, instead of at the file's size or not at all (production audit B1, decision `query-memory-budget`). That covers `doc()` and `collection()` of files and web addresses, `parse-xml`, `parse-xml-fragment`, `json-to-xml`, XML query variables, the text of a request's variables, and a transformation's parameters and text source. A file whose tree would not fit is refused before it is read, with a message saying how much memory it would take. **Queries over XML files of more than about 280 MB that ran before now fail with `urdr:LIMT0001`**; raise `query_memory` for them.
- `urdr-server`: all queries and transformations together now share a memory budget, `[limits] query_memory_total` (`--max-query-memory-total`): by default half the machine's memory, or of the container's limit on Linux, and 8 GiB where it cannot be read. A query that needs memory while the others hold all of it fails at once with the new error `urdr:LIMT0005`, which says the server is busy: nothing was changed, and the same query may run when sent again later. The HTTP API answers it with `503`. Before, 16 queries over a 100 MB file took 7.9 GB of a 15 GB machine; now the server stays within its budget (decision `query-memory-budget`).
- `urdr-server`: the default `query_memory` is now 2 GiB instead of 1 GiB, so a single query can still read an XML file of about 280 MB now that trees count at their real size. The server prints both memory limits at startup and warns when the budget for all queries is smaller than one query's limit.
- `urdr-client`, `@urdr/client`: `ServerError::is_server_busy()` and `UrdrError.isServerBusy` tell `urdr:LIMT0005` ("busy, try again later") from other errors.
- `urdr-nodestore`: a document read from the store keeps the bytes of
  its chunks and reads names, text and attribute values from them when
  they are asked for, instead of building a record with its own strings
  for every node (decision `lazy-records`, performance review finding
  R2). `StoredDocument::records()` builds the records on first use.
  Indexed lookups are about half again as fast and a scan of a
  collection takes about a third less time; a decoded document takes
  about half the memory. The on-disk format does not change.
- `urdr-nodestore`: `StoredDocument::to_xml` writes a stored document as
  XML text straight from its records, without first copying every name
  and string into a list of parser events. The engine returns stored
  documents with it; the text is byte for byte what it was (performance
  review finding R6).
- `urdr-xml-serialize`: `EventWriter` writes what `write_events` writes,
  one event at a time and from borrowed strings; text and attribute
  values are escaped a run of characters at a time.
- `urdr-engine`: stored documents are decoded on the thread that asked for
  them, not on their database's thread, which now only fetches their
  chunks, about 256 KiB per job (decision `caller-thread-decode`,
  performance review finding R3). On the 100 MB dictionary, four clients
  get 8,000 indexed lookups a second where they got 3,300, and a lookup
  beside a scan of the collection waits at most 21 ms, not 2 seconds. A
  compaction waits for reads that are between two batches.
- `urdr-nodestore`: `NodeStore::read_partial_encoded` reads the chunks a
  partial read needs without decoding them, and `EncodedPartial::decode`
  decodes them on any thread; `NodeStore::read_next_bytes` and
  `EncodedDocument::append` fetch a big document in pieces;
  `NodeStore::name_table` keeps the table until a name is added.
- `urdr-bench`: `urdr-readbench` measures reads through the engine by one
  and by several clients, and lookups beside a collection scan
  (`docs/testing/benchmarks.md`).
- `studio`: attribute suggestions leave out the attributes the tag already has (ST-11).
- `studio`: Ctrl/⌘. opens suggestions for wherever the cursor is in every editor; pointing at an attribute in a document tab shows the values the schema allows, the document's ids or the values it already uses; problem tooltips show their kind (well-formedness, references, schema) in a readable size (ST-11).
- Studio: after Upload folder or a dropped folder skipped images, PDFs or
  other files, the message offers to store just those too, byte for byte
  (decision `import-all-files`).
- `urdr-client`, `urdr-engine`, `urdr-shell`: `urdr import --all`, `\import ... --all`,
  `ImportFiles::All` and the TypeScript client's `all: true` also store
  images, PDFs and every other file of a folder byte for byte as binary
  resources; hidden files and folders are still skipped. Every import
  now skips eXist-db's `__contents__.xml` backup descriptors, and
  `urdr import` notes skipped files that `--all` would keep (decision
  `import-all-files`).
- Studio: a click anywhere in an entry of a document's Problems list moves the editor's cursor to that problem, not only a click on its line and column.
- Studio: every tab's toolbar follows one set of rules: where the text
  lives first (also for queries, and "Unsaved" for tabs kept only in
  Studio), text-only buttons with ⋯ as the only icon, one filled button
  for the tab's main verb, and "Save" only for writing the file back where
  it lives. A project file's Save to database moves into ⋯ as **Copy to
  database…** (**Update the database copy** once linked)
  (`docs/studio/design.md`, `docs/guide/studio.md`).
- Studio: every tab now has the toolbar's **⋯** menu, not only queries:
  the editing helpers, copy, download and the file's place everywhere,
  plus per kind **Query this document** and **Transform with a new
  stylesheet** for documents and **Copy link for documents** (an
  `xml-model` line) for schemas (`docs/guide/studio.md`).
- `urdr-server`: `[backups]` in `urdr.toml` and `urdr serve` flags set the folder backups are kept in (`folder`, `--backups-folder`, which must exist; `urdr upgrade` uses it too) and a schedule the server backs up by itself: `every`, `at` (time of day in the server's timezone), `keep` (scheduled backups kept per database, 7 by default) and `databases`. Each run is in the diagnostic log and on the metrics page (`urdr_scheduled_backups_total`, `urdr_scheduled_backup_last_success_timestamp_seconds`) (PR-05, decision `backup-schedule`).
- `urdr-engine`: `Engine::scheduled_backup` makes a backup marked as scheduled and deletes the oldest scheduled ones beyond the number kept, never those made by hand; `Engine::database_names` (PR-05).
- `urdr-server`: administrators can copy a backup off the server's machine and back
  (PR-06, decision `backup-transfer`, protocol 1.19): `TransferBackup` and
  `BackupTransfer` list a backup's files, read them in pieces and upload them as a
  new backup; `urdr backup DATABASE FOLDER [--id ID]` and `urdr upload-backup FOLDER
  DATABASE`, `\download-backup` and `\upload-backup` in the shell,
  `download_backup` and `upload_backup` in `urdr-client`, and `downloadBackup` and
  `uploadBackup` in the TypeScript client for Node.js.
- `urdr-client`: an export's `urdr-export.json` lists each collection's full-text and range indexes and a value index turned off, and an import declares them again once the documents are stored; an index of the same name declared otherwise stops the import before anything is stored, one declared the same is kept, and `urdr import --no-indexes`, `\import ... --no-indexes` and `ImportOptions::skip_indexes` leave them out (PR-04, decision `xml-export`).
- `@urdr/client`: `exportPath` writes the index settings into the manifest as the Rust client does, and `importPath` and `importFiles` declare them again, with `skipIndexes` to leave them out (PR-04).
- Studio: Settings › Backups copies a backup off the server and back (PR-06,
  decision `backup-transfer`). Administrators download one into a folder (Chrome,
  Edge, the desktop app) or as a zip (other browsers), and Upload a backup sends
  such a folder to the server as a backup to restore. The TypeScript client's new
  `downloadBackupTo` and `uploadBackupFrom` copy through any sink or source;
  `downloadBackup` and `uploadBackup` use them.
- Studio: Export to folder (Chrome, Edge, the desktop app) or Export as zip (other
  browsers) in a database's or collection's menu writes what `urdr export` writes,
  and Upload folder says how many indexes it declared from an export's manifest
  (PR-04, decision `studio-export`). The TypeScript client's new `exportTo`
  writes an export into any `ExportSink`; `exportPath` uses it.
- `urdr-client`: `urdr export DATABASE FOLDER [COLLECTION]` and `\export` write a database, or one collection, into a new or empty folder as plain files, read at one moment in a transaction, with names files cannot hold written another way and `urdr-export.json`, written last, mapping them back; `urdr import FOLDER DATABASE /` reads it and gives back the same names and kinds, and can now import into a database's top level. `Client::export`, `read_manifest`, `export_file_name` (PR-04, decision `xml-export`).
- `urdr-protocol`: protocol 1.18 adds `ListCollection.transaction`, listing as an open transaction sees the database; served by `urdr-server`, `Transaction::collections` and `Transaction::list` in `urdr-engine`, `GET` on collections with `Urdr-Transaction` in `urdr-http-api`, `\ls` in an open transaction, `Transaction::list_collection` in the Rust client and `Transaction.listCollection` in the TypeScript client (PR-04).
- `@urdr/client`: `exportPath` in Node.js writes an export as `urdr export` does; importing a folder with `importPath` or `importFiles` reads an export's `urdr-export.json` (`parseManifest`, `exportFileName`), and collection `"/"` imports into the database's top level (PR-04).
- `urdr-engine`: a database just created or restored, and the small settings
  files (opened folders, kept limits, downloaded schemas), survive a power cut
  once acknowledged: the folder is synced after each rename (production
  readiness audit).
- `docs`: the server guide no longer says HTTP API requests are left out of
  the request log; they are logged like Ratatoskr requests.
- `urdr-txn`: record decision `write-lock-copies`: write locks keep a
  copy of every key for now, which makes replacing a 1 GB document take
  about 9 minutes and 5.6 GB; the measurements and when to revisit are
  in the decision.
- `urdr-catalog`, `urdr-engine`: a document of more than 16 MB is stored
  a batch of records at a time, with its path and value entries sorted
  in a bounded amount of memory; its full-text and range entries follow
  right after its transaction (`Catalog::index_pending`), read a part of
  the document at a time. Storing a 1 GB document peaks at about 3.9 GB
  with a 1 GiB page cache; before, it did not fit in memory.
- `urdr-catalog`: replacing or deleting a document of more than 16 MB
  reads it a part at a time to remove its entries, instead of whole.
- `urdr-index`, `urdr-fulltext`: full-text and range entries can be
  added and removed a part of a document at a time (`FullTextParts`,
  `RangeParts`); range keys are read in parts only when every step goes
  down from the node (`KeyEvaluator::reads_subtree_only`).
- `urdr-nodestore`: a partial read for many nodes at once
  (`NodeStore::read_partial`) no longer compares every record it keeps
  with every target, so reading 4,096 nodes' subtrees takes about 0.2 s
  instead of 4.6 s in a 94 MB document.
- `urdr-nodestore`, `urdr-index`: a document can be stored a batch of
  records at a time (`StreamParser`, `NodeStore::write_doc`), with its
  path index entries sorted in a bounded amount of memory
  (`PathIndex::entries`), writing the same chunks and entries as a store
  of the whole document. Not used by the server yet.
- `urdr-index`: value index entries of a document stored in batches are
  collected the same way (`ValueIndex::entries`), with the document's
  text kept in memory up to 32 MB and in a file beyond that.
- `urdr-nodestore`: storing a document builds its records straight from
  the parser instead of keeping all of its events, and keeps records and
  node links smaller in memory. The server parses into records on the
  caller's thread and frees the text first. Storing a 94 MB document now
  peaks at 1.4 GB instead of 3.3 GB and takes 15 s instead of 18 s.
- `urdr-bench`: `urdr-storebench` times one large document's store and
  reports peak memory for each step.
- `docs`: refresh the user guide to `main` at `c582a39`: `declare
  revalidation strict` and `lax` for update queries, the shell's
  `\store --create` and `--replace`, `urdr import --all`,
  `disable-output-escaping` and `urdr:unescaped-text`, schema location
  hints in schema-aware XSLT, and the 26 Nov QT3 pass rates and nightly
  benchmark.
- `xtask`: `cargo xtask check-parity` checks that every field of the wire protocol is listed in `docs/parity/protocol-fields.txt` with, for the shell, Rust client, TypeScript client, Studio and HTTP API, `yes`, `n/a` or `gap`; CI runs it on every pull request, and CLAUDE.md's "Every tool gets the feature" rule gains a checklist (decision `tool-parity-check`).
- `urdr-shell`: `\store` and `\store-binary` take `--create` (only if nothing is at the path yet) or `--replace` (only over what is there), also inside a transaction; without either they create or replace as before.
- `studio`: a stylesheet tab can start in an initial mode (under Parameters, instead of an initial template), and its Source can be an open XML tab, whose text is sent as it is now, saved or not.
- `studio`: My account › **Create token…** makes a login token for scripts, the shell and the HTTP API, as the shell's `\token` does, and can revoke it.
- `studio`: the New full-text index dialog can file Czech and Latin words under their lemmas (protocol 1.14), and the index's card says "with lemmas".
- `studio`: a stylesheet's mode warnings (`warning-on-no-match`, `warning-on-multiple-match`) are labelled "mode warning" under Messages, apart from `xsl:message`.
- `studio`: the server log shows an HTTP API request's method, path and status.
- `clients/typescript`: external variables and stylesheet parameters named `Q{uri}local` are sent in their namespace (`variableName` splits such a name); before, the whole text was sent as a local name and the value never arrived.
- `studio`: the Variables dialog takes a variable in a namespace as `Q{uri}name = value`.
- `studio`: put every card on the Home page on one twelve-column grid, so the
  database tiles line up with the cards above and below them; the tiles fit
  in one row ending with New database, with Browse all for the rest.
- CI: the Rust tests are built once and run in four parts at the same time,
  so a full run no longer hits the test job's time limit (decision
  `ci-test-parts`, `docs/ci.md`).
- `urdr-xslt`: accumulators apply only to the trees XSLT 3.0 section
  18.2.2 names: the initial match selection takes the initial mode's
  `use-accumulators` (none without an `xsl:mode` declaration), and so do
  the documents `xsl:source-document` and `xsl:merge-source` read. Every
  accumulator applies to other trees. `accumulator-before` and
  `accumulator-after` on a tree the accumulator does not apply to raise
  `XTDE3362`. `urdr-xq-exec`: the new functions `urdr:use-accumulators`
  and `urdr:accumulator-applicable` keep the marks (X-05).
- `urdr-qt3-runner`: the XSLT 3.0 runner compares an `assert-xml`
  result that differs from the expected XML again without
  whitespace-only text nodes, as the suite's expected results assume
  (Martin's choice). 31 more tests pass: 11,623 of 11,840 (X-05).
- `urdr-qt3-runner`: the XSLT suite's tests on its own catalog run. `scripts/fetch-xslt30.sh` also checks out `admin/catalog-schema.xsd` and `admin/xml.xsd`, and the runner offers a schema an environment names for its sources to an `xsl:import-schema` without a location. XSLT 3.0: 11,784 of 11,840 (X-05).
- `urdr-xq-functions`: the test that counts the built-in functions knows the two `urdr:result-document` functions (X-05).
- `urdr-xslt`: report circular accumulators (`XTDE3400`) and keys (`XTDE0640`)
  as errors instead of running out of stack, skip local variables nothing
  refers to, and clear the current template rule inside `xsl:copy` with
  `select` (`XTDE0560`) (X-05).
- `urdr-xq-exec`: add `urdr:guard($key, $code, $f)`, which raises `$code`
  when a call with the same key is already being evaluated (X-05).
- `urdr-xq-exec`: `validate` looks in the schemas the host has loaded
  (`DynamicContext::validation_schemas`) when no in-scope schema
  declares the node, and uses them for `xsi:type`; names in the query
  still need `import schema` (decision `validate-host-schemas`).
- `urdr-qt3-runner`: QT3 environments' schemas are offered to `validate`
  that way. The XSLT runner offers `XSD_1.1` and answers
  `package_version_resolution` for the highest version. A new page,
  `docs/testing/conformance-exceptions.md`, lists the tests that still
  fail and every departure from the standards, with its reason.
- `urdr-xslt`: `xsl:namespace` accepts any namespace URI in the lexical
  space of XSD 1.1's `xs:anyURI`, such as `####`; only the `xmlns`
  namespace and values outside that space are `XTDE0905`.
- `urdr-xslt`: `xsl:copy-of` at the top of a template gives new nodes also when the template is called for the value of a variable or function with `as`; before, the nodes selected were delivered themselves, with their parents. With a raw result (`TransformOptions::raw`, `"delivery-format": "raw"` of `fn:transform`, or an output definition with `build-tree="no"`), `xsl:copy-of`, `xsl:copy` of a text node or attribute, and the built-in rules of `deep-copy` and `shallow-copy` deliver copies as well (X-05).
- `urdr-xsd-types`: a double or float cast to `xs:decimal` gives its
  exact value, since decimals keep every digit. The QT3 runner offers
  `arbitraryPrecisionDecimal`, and `directory-as-collection-uri`: a
  collection URI naming a folder of the suite holds its XML documents.
- `urdr-xslt`: `disable-output-escaping="yes"` on `xsl:text` and
  `xsl:value-of` writes the text without escaping, outside temporary
  output state; `CompileOptions::ignore_disable_output_escaping` turns
  it off. Text nodes carry the mark (`urdr:unescaped-text`,
  `TreeSource::escaping_disabled`), and the serializer writes marked
  text as it is (decision `disable-output-escaping`, X-05).
- `urdr-xslt`: `read_stylesheet` compiles a stylesheet embedded in a
  document when its URI has a fragment identifier (`doc.xml#style1`), and
  a module whose outermost element has a false `use-when` is read as an
  empty module. The XSLT runner offers
  `xsl-stylesheet-processing-instruction` (X-05).
- `urdr-xslt`: `fn:function-lookup` in the target expression of `xsl:evaluate` finds the
  XSLT functions (`document`, `key`, `system-property` and the rest), as it does in the
  other expressions of a stylesheet. Before, it found none, and calling the result was
  `XPTY0004`. Calling them by name there stays `XTDE3160` (decision
  `evaluate-function-lookup`, X-05).
- `urdr-xslt`: `key#2`, `key#3` and `current-output-uri#0` can be referenced and looked up
  like the other XSLT functions; `function-lookup` gave nothing for them before (X-05).
- `urdr-xq-exec`: `xpath:evaluate` takes a `function-lookup` option, a function of a name
  and an arity that `fn:function-lookup` in the expression asks when it finds no function
  itself (X-05).
- `urdr-xslt`: EXSLT's `exsl:document` is run as `xsl:result-document`, and `element-available('exsl:document')` is true, so XSLT 1.0 stylesheets that write several files with it, such as DocBook's chunking stylesheets, run unchanged (decision `exsl-document`) (X-05).
- `urdr-engine`: a `file:` URI given to `fn:collection` or `fn:uri-collection` names a folder, and the collection is its files: those named `*.xml`, or those a `select` pattern matches (`file:///srv/tei/letters?select=1848-*.xml`), with `recurse=yes` also those of the folders inside. It needs the `files` grant and an opened folder, as `fn:doc` and `file:list` do; symbolic links are left out (decision `folder-collections`) (X-05).
- `urdr-xq-exec`: `FolderCollection` reads such a URI and walks the folder through a listing the host gives (X-05).
- `urdr-compare`: `urdr-xslt-run` reads a folder under its root as a collection, by the same rules (X-05).
- `urdr-xml-serialize`: the `html` and `xhtml` methods write the C1
  control characters (U+007F to U+009F) as character references, as
  HTML5 requires. The XSLT runner offers `HTML4` and `HTML5`.
- `urdr-xslt`: `Entry::Mode` can name the unnamed mode
  (`Q{http://www.w3.org/1999/XSL/Transform}unnamed`); the default mode is
  always an eligible initial mode; in a package, a mode only
  `xsl:apply-templates` names is private (`XTDE0045`) (X-05).
- `urdr-xslt`: `xsl:merge-key` accepts a computed `collation` (X-05).
- `urdr-xslt`: `warning-on-no-match` and `warning-on-multiple-match`
  report warnings through `Messages::take_warnings` (X-05).
- `urdr-xslt`: a static variable with a `visibility` other than
  `private` is `XTSE0020` (X-05).
- `urdr-xslt`: a stylesheet function named like the constructor function
  of a schema type is `XTSE0770` (X-05).
- `urdr-xslt`: `item-separator="#absent"` on `xsl:output` and `xsl:result-document` sets no
  item separator, and on `xsl:result-document` it takes away the one of the output
  definition (XSLT 3.0, sections 25.1 and 26). It was taken for the separator itself. The
  XSLT 3.0 suite passes 11,794 of 11,840 applicable tests (X-05).
- `urdr-xq-plan`: `declare default collation` is for the module it is written in (XQuery 3.1,
  section 4.4). A library module's declaration was ignored: its functions and variables
  compared with the importing query's default collation, and `default-collation()` in them
  gave that one. A library without a declaration no longer takes the importing query's, and a
  module can declare the codepoint collation over a default the host gives. An inline
  function written inside the `urdr:default-collation` pragma keeps that collation wherever
  it is called (X-05).
- `urdr-xslt`: more XSLT 3.0 conformance (X-05). The built-in template
  rules apply templates to the members of an array; `group-starting-with`
  and `group-ending-with` patterns see local variables named `$p`;
  `xsl:strip-space` and `xsl:preserve-space` need declared prefixes
  (`XTSE0280`); the global variables of a used package have no context
  item, and one that requires it is `XTTE0590`; an overridden required
  parameter is no longer required; `fn:function-lookup` in a used
  package finds that package's own functions; `function-available` finds
  stylesheet functions and the functions XSLT adds.
- `urdr-xq-exec`: in XPath 1.0 compatibility mode an empty argument where
  a number is expected is `NaN`, so `round(())` is `NaN`; a namespace
  node that binds the prefix namespace fixup chose for an element's name
  makes that binding the element's own, so a later conflicting one is
  `XQDY0102`.
- `urdr-xq-functions`: the format token `α` of `xsl:number` and `fn:format-integer` counts the final sigma (17 is `ρ`, 18 is `ς`, 19 is `σ`), as other processors do. With a Greek language (`lang="el"`) it stays the alphabet of 24 letters (decision `greek-numbering-final-sigma`) (X-05).
- `urdr-xslt`: `xsl:try` with `rollback-output="no"` raises `XTDE3530` for an error it would catch once an instruction of its body has delivered output in final output state. Before, it caught the error. With the default `rollback-output="yes"` nothing changes (decision `try-without-rollback`) (X-05).
- `urdr-xq-functions`: in date and time pictures, an a.m./p.m. marker is no longer padded to the least width (`[PNn,3-3]` gives `Am`), and a timezone with a greatest width of one to three and no other format shows the hours alone when the minutes are zero (`[z,2-2]` gives `GMT-05`, before `GMT-05:00`) (X-05).
- `urdr-engine`: the warnings a mode asks for (`warning-on-no-match`,
  `warning-on-multiple-match`) come back among a transformation's
  messages, in order, as text starting with `warning: `, so the shell,
  the HTTP API and the clients show them (X-05).
- `urdr-xslt`: `Messages` keeps messages and warnings in one ordered
  list of `Note`s (`Messages::take_all`) (X-05).
- Docs: the conformance exceptions page says the test runners stay
  offline now that the server can let queries fetch from opened hosts.
- `urdr-xq-functions`: `fn:format-dateTime` and its date and time variants
  look up a `$place` timezone name in the bundled IANA timezone database,
  so every zone and its daylight-saving history is known (X-04).
- `urdr-xslt`: `xsl:strip-space` and `xsl:preserve-space` of a used package decide the stripping of the documents that `doc`, `document`, `collection`, `xsl:source-document` and `xsl:merge-source` read from the code of that package, as XSLT 3.0 section 4.3 says. A host offers the documents for those rules through `TransformOptions::package_documents`. XSLT 3.0: 11,788 of 11,840 (X-05).
- `urdr-xq-exec`, `urdr-xq-plan`: the pragma `urdr:documents N` makes the code in its body read the host's document set `N` (`DynamicContext::document_sets`) (X-05).
- `urdr-xslt`: test a pattern step whose predicates do not depend on
  position on the node alone, not against all its siblings, so applying
  templates to many children of one element is no longer quadratic
  (5,000 children: 37 s to 0.2 s) (X-05).
- `urdr-xslt`: a static error of an expression that is found when a stylesheet is prepared, such as a variable that is not declared (`XPST0008`) or a function that does not exist (`XPST0017`), now says where the expression is written: module, line and column (X-05).
- `urdr-xq-analyze`: the message for a variable that is not declared names it as written, with its prefix (`$err:code`, not `$code`) (X-05).
- `urdr-xml-serialize`: the `adaptive` output method writes a character its encoding lacks as a character reference wherever it stands, in a comment, a name or an atomic value too, where it raised `SERE0008`; Serialization 3.1 leaves this recovery to the implementation, and the other methods are unchanged (X-05).
- `urdr-xslt`: an attribute value template makes its values into a
  string as simple content, so adjacent text nodes join without a space,
  and with XSLT 1.0 behaviour takes only the first item (X-05).
- `urdr-xslt`: `xsl:apply-imports` looks only at the template rules of
  modules imported into the stylesheet level of the current rule, not at
  those of a module imported beside it (X-05).
- `urdr-xslt`: a static variable keeps its compile-time value at run
  time when a variable of higher import precedence that is not static
  has the name of a static variable its expression used (X-05).
- `urdr-xslt`: `xsl:number` with a `format` that has no formatting token
  uses the whole string as prefix and as suffix (X-05).
- `urdr-xq-functions`: `fn:idref` takes each string of its argument as
  one ID and no longer splits it at whitespace (X-05).
- `urdr-xslt`: `xsl:catch` tells where the error was raised. `$err:module` is the URI of the stylesheet module, `$err:line-number` and `$err:column-number` the line and column of the failing expression, or of the instruction for an error the instruction raises itself; they were empty before (X-05).
- `urdr-xq-exec`: `DynamicContext::error_places` lets a host tell `catch` clauses the module, line and column of an expression's span. An error a `catch` clause raises in code the host knows no place for keeps the span of the error it caught (X-05).
- `urdr-xq-exec`: an error raised inside a module that `fn:load-xquery-module` loaded, where the module has no place of its own, is reported at the call of the loaded function. Its span was one of the loaded module's text, read as a span of the query (X-05).
- `urdr-xslt`: an untyped value that a general comparison compares with an `xs:QName` (`@ref = node-name(.)`) resolves its prefix with the namespaces of the stylesheet element the expression is written on, and an unprefixed one is in the `xpath-default-namespace`. It was `FONS0004` for every prefix before (X-05).
- `urdr-xq-exec`: `DynamicContext::expression_namespaces` lets a host give the namespaces of each expression of the main module for such a comparison. Under the XPath 1.0 rules the comparison resolves prefixes too, with the host's or the module's namespaces; it resolved none before (X-05).
- `urdr-xslt`: copies made by `fn:copy-of`, `fn:snapshot` and validated
  `xsl:copy-of` with `copy-accumulators="yes"` keep the accumulator values
  of their originals (X-05).
- `urdr-xq-exec`: add `urdr:copy-accumulators` and
  `urdr:accumulator-original` (X-05).
- `urdr-xslt`: a copy keeps the base URI of its original (`xsl:copy`, `xsl:copy-of`,
  `fn:copy-of`, `fn:snapshot`, the built-in `shallow-copy` and `deep-copy` rules), and a
  shallow copy of a document keeps its unparsed entities; `xsl:copy` and the built-in copy
  rules make a new node from a text node or attribute where it is delivered as it is, and
  the built-in rules keep type annotations; a result tree has its URI as base URI (the base
  output URI, or the absolutized `href`), and results are told apart by that URI; a
  validated `xsl:result-document` raises its error where `xsl:try` catches it (X-05).
- `urdr-xq-exec`: a deep copy of a document or element (`copy … modify`, `transform with`,
  `validate`) keeps the base URI of the original; the pragma `urdr:copy-base-uri` gives a
  constructed element or document the base URI of the node it is a shallow copy of (X-05).
- `urdr-xml-parse`: `TreeBuilder::copied_base_uri` (X-05).
- `urdr-qt3-runner`: the XSLT runner resolves a source's `uri` against the test set and
  gives a test without an output file a base output URI (X-05).
- `urdr-xslt`: `system-property('xsl:supports-streaming')` answers `yes`
  (X-05).
- `urdr-xslt`: a document parsed as input to a transformation leaves out
  whitespace-only text in elements its DTD declares with element
  content, unless `xml:space="preserve"` is in force; stored documents
  and documents a query reads keep it (decision
  `source-element-content`, X-05).
- `urdr-xslt`: `xsl:include` and `xsl:import` can name a stylesheet
  embedded in a document (`href="doc.xml#id"`), and an element of a
  stylesheet written in an external entity has the entity's location as
  its base URI (X-05).
- `urdr-xslt`: a static expression can refer to
  `available-system-properties#0`, and a global variable's expression
  sees the base URI of its own module in `static-base-uri()` (X-05).
- `urdr-xml-parse`: an element written in an external entity has the
  entity's location as its base URI in an in-memory tree
  (`Parser::entity_location`, `TreeBuilder::event_of`); new
  `declared_encoding` (X-05).
- `urdr-engine`: `fn:unparsed-text` reads a file that starts with an XML
  declaration in the encoding it declares when the call names none
  (X-05).
- `urdr-xslt`: the values of an accumulator are found in one visit per
  tree and kept, instead of one walk from the root per call (a 200 KB
  document with a thousand calls: 75 s before, 0.2 s now);
  `accumulator-before` and `accumulator-after` without a context item
  are `XTDE3350`, and a value of the wrong type is `XPTY0004` (X-05).
- `urdr-xslt`: an attribute set sees the focus of the instruction that
  uses it (`position()`, `last()`), and keeps the caller's current mode
  and current template rule for `mode="#current"`, `xsl:next-match` and
  `xsl:apply-imports` (X-05).
- `urdr-xslt`: `xsl:merge` merges snapshots for a source declared
  streamable, reports an unsorted input (`XTDE2220`) at the group that
  reaches it, and takes only strings in `for-each-source`; `fn:snapshot`
  keeps the type annotation of the node (X-05).
- `urdr-xslt`: an error in a predicate of a pattern means no match; a
  pattern has no captured substrings (`regex-group()` is empty there);
  `element-available` with an unprefixed name uses the default namespace
  in scope (X-05).
- `urdr-xslt`: `xsl:catch` can name the XSLT codes of errors the engine
  raises in its own terms (`XTDE0420`, `XTDE0430`, `XTDE0440`,
  `XTDE0450`, `XTDE0640`, `XTDE1030`) (X-05).
- `urdr-xslt`: decimal formats and namespace aliases are local to their
  package; two attributes of a literal result element that an alias
  gives the same name are `XTSE0813`; attribute sets that use each other
  in a circle across packages are `XTDE0640`; an overriding component
  may differ from the overridden one in union types with the same
  members, and a used package's schema imports join the using
  package's (X-05).
- `urdr-xslt`: `fn:stream-available` is also true for a resource that is
  XML as far as its first start tag; `xsl:source-document` with an
  `href` that is not a URI is `FODC0005`; `document()` and
  `xsl:source-document` take fragment identifiers; a static expression
  can read the stylesheet's own modules with `doc()`; a streamable
  attribute set that uses one that is not is `XTSE0730`; `xsl:evaluate`
  honours `schema-aware`; `fn:transform` runs the streamability analysis
  when the call asks for a processor that supports streaming (X-05).
- `urdr-xq-functions`: new `urdr:xml-starts($text)`, also in the
  TypeScript client's function list; `fn:resolve-uri` accepts spaces and
  keeps them (X-05).
- `urdr-xq-exec`: `xpath:evaluate` takes the boolean option
  `schema-aware` (X-05).
- `urdr-xml-parse`: a processing instruction at the top of an external
  entity has the entity's location as its base URI (X-05).
- `urdr-qt3-runner`: `assert-type` in the XSLT runner checks the result
  as delivered (a document node unless the test asks for a raw result);
  a source streamed into a streamable initial mode is the initial match
  selection only (X-05).
- `urdr-xq-functions`: indented `fn:xml-to-json` output puts a space after
  each key's colon (X-05).
- `urdr-xslt`: a `filter` or `shallow-descent` stylesheet function must have
  a striding body and a `deep-descent` one a crawling body, as the
  streamability rules say; a grounded body is `XTSE3430` (X-05).
- `urdr-xslt`: with `on-no-match="deep-skip"` a document node still applies
  templates to its children (X-05).
- `urdr-xslt`: a single step on any forward axis, not just `child` and
  `attribute`, takes its node test's default priority, and
  `document-node(element(*))` takes that of `element(*)` (X-05).
- `urdr-xslt`: a stylesheet function declared `new-each-time="no"` keeps
  its results for the run, so calls with identical arguments return the
  same nodes; `cache="yes"` keeps the results of calls that made no new
  node and wrote no message, so doubly recursive functions such as
  Fibonacci run in linear time (X-05).
- `urdr-xq-exec`: the results of `memo` functions are also kept for
  arguments that hold atomic values or several items, keyed by type and
  value; `%Q{urn:urdr:internal}memo-unobserved` keeps a result only
  when the call cannot be told from a second run (X-05).
- `urdr-engine`, `urdr-validate-wasm`: documents a stylesheet reads with `doc()`, `document()`, `collection()`, `xsl:source-document` and `xsl:merge-source` follow its `xsl:strip-space` and `xsl:preserve-space`, as the source document does, in the `Transform` request, in `fn:transform` and offline. Stored documents stay as they are: a stripped copy is built for the run and counts toward its memory limit (decision `strip-space-read-documents`, X-05).
- `urdr-xslt`: `rebuild_documents` gives a host whose documents are trees the stylesheet's whitespace rules, and `TransformHost::documents_keep_whitespace` asks for it in `fn:transform`. The streaming executor passes `package_documents` on to the rules it runs (X-05).
- `urdr-xslt`: a result document that an `xsl:try` finished before a caught error stays among the results, and a second result document with a taken URI inside `xsl:try` fails with `XTDE1490` where its instruction stands, so `xsl:catch` sees it (decision `result-documents-in-try`). XSLT 3.0: 11,786 of 11,840 (X-05).
- `urdr-qt3-runner`: the documents of an environment's collections are read again with the whitespace rules of a used package for the code of that package, as the documents `doc()` names already were. XSLT 3.0: 11,789 of 11,840 (X-05).
- `urdr-xml-validate`: an attribute added from a default or fixed value in a namespace its element has no prefix for brings a namespace binding with it (`ns0`, `ns1`...), which the element's descendants inherit. Such a default was reported as not supported before (X-05).
- `urdr-xml-validate`: a schema document for the XSD namespace may define a type with the name of a built-in one, as the schema for schema documents does for `xs:anyType`; the built-in type stands. It was `sch-props-correct.2` before (X-05).
- `urdr-xslt`: `type="xs:untypedAtomic"` on an element validates it as an `xs:string` and annotates it `xs:untypedAtomic`; the element stayed `xs:untyped` before (X-05).
- `urdr-xslt`: validation in a stylesheet also finds declarations in the schemas the host has loaded, through the new `TransformOptions::validation_schemas` (decision `validate-host-schemas`) (X-05).
- `urdr-xslt`: of the `xsl:import-schema` declarations for one namespace only those with the
  highest import precedence are used; a schema document named twice is read once; a document
  at `schema-location` with another target namespace than the declaration's is `XTSE0220`;
  a host can know schemas by namespace (`ModuleLoader::schema_documents`), and then
  `schema-location` is not read (X-05).
- `urdr-xml-validate`: a schema location hint for a namespace the schema has is ignored
  instead of reported unsupported; values of types derived from `xs:ENTITY` are checked
  against the document's unparsed entities (X-05).
- `urdr-xml-serialize`: the adaptive method writes nodes with an XML declaration unless
  `omit-xml-declaration` is set, as the XML method does (X-05).
- `urdr-qt3-runner`: the XSLT runner reads expected results in their declared encoding,
  lets an initial match selection call `doc()`, knows the environment's schemas by
  namespace, and reads environment schemas with assertions (X-05).
- `urdr-engine`: a stylesheet the server runs, by a transform request or by `fn:transform` in a query, loads stored XQuery library modules with `fn:load-xquery-module`, with the permission and trust rules of queries; a relative location hint resolves against the stylesheet. The function was switched off there before (`FOQM0006`) (decision `stylesheet-query-modules`, X-05).
- `urdr-xslt`: `TransformHost::modules` lets the host of `fn:transform` offer XQuery modules to the stylesheet it runs; the default offers none (X-05).
- `urdr-xslt`: `fn:transform` runs a package directly. `package-name`, with an optional `package-version` (a version or a range such as `1.*`), finds the package where `xsl:use-package` would, in the database that `stylesheet-base-uri` or the query's base URI names; `package-location`, `package-node` and `package-text` are read as their `stylesheet-` counterparts. These options answered `FOXT0002` before (X-05).
- `urdr-xslt`: a template with `as` may write result documents. The declared type is checked on the template's own result; the `xsl:result-document` in its body made it `XTTE0505` before (X-05).
- `urdr-collation`: the UCA parameter `backwards=yes` (accents compared
  from the end, as in Canadian French) for the root order, English and
  French (X-05).
- `urdr-xq-functions`: `fn:parse-xml` reads external entities and the
  external DTD subset as the host gives resources to `fn:unparsed-text`,
  and parses without them when it cannot (X-05).
- `urdr-xdm`: dates and times hold years up to 4,294,967,295 (2^32 - 1),
  so arithmetic past year 2,147,483,647 no longer fails with `FODT0001`
  (X-05).
- `urdr-xq-analyze`: `instance of`, `treat as`, `cast as` and
  `castable as` check their type before their operand, so the type's
  error is the one reported (X-05).
- `urdr-xslt`: a stylesheet can call `fn:load-xquery-module`. The host offers the XQuery library modules in the new `TransformOptions::modules`; without them the function is switched off (X-05).
- `urdr-xq-exec`: `fn:load-xquery-module` answers `FOQM0006` instead of `FOQM0002` when the host offers no module source, the code Functions and Operators gives for a function that is switched off. A source that has no module of the namespace still answers `FOQM0002` (X-05).
- `urdr-xq-exec`: `urdr:result-document($uri, $result)` notes a finished result document for the run and raises `XTDE1490` where it stands for a URI that is taken, and `urdr:result-documents()` gives what was noted; a caught error does not undo the notes. This is the evaluator's part of keeping result documents finished inside `xsl:try` (decision `result-documents-in-try`, X-05).
- `urdr-xq-update`: `declare revalidation strict` and `lax` revalidate
  each tree an update list changes (`upd:revalidate`); an invalid tree
  raises `XQDY0027` and nothing changes. `urdr-xq-exec` records the mode
  in the list (`PendingUpdates::set_revalidation`), validating as
  `validate strict` or `lax` would. `urdr-engine`: stored documents are
  checked the same way before they are saved, and stay untyped.
  `urdr-xq-analyze` no longer raises `XUST0026` (decision
  `update-revalidation`, X-05).
- `urdr-xslt`: `xsl:result-document` validates its result tree
  (`validation` and `type`), `xsl:copy` validates its copy, and
  `xsl:copy-of validation="strip"` makes untyped copies inside temporary
  trees. Copies keep `is-id` and `is-idrefs` under `strip`, `fn:copy-of`
  keeps types, `preserve` raises `XTTE0950` for copies that lose the
  namespaces of their QName content, and a bad `xsi:type` is `XTTE1510`
  under `lax`. `type-available` knows `xs:anyType`, `xs:anySimpleType`,
  `xs:untyped`, the built-in list types and the imported schema's types.
  A pattern whose test raises an error does not match, and `namespace::*`
  matches a parentless namespace node (X-04).
- `urdr-xq-plan`: `LowerOptions::strip_keeps_ids`, for hosts whose copies
  under `construction strip` keep their ID properties (X-04).
- `urdr-xq-exec`: `element(*, U)` and `attribute(*, U)` with a pure union
  type `U` match nodes of its member types, and the copies of XQuery
  Update's `copy $v := ...` keep their types under `construction
  preserve` (X-04). `urdr:validate` validates an element with `xsi:type`
  strictly without a declaration of it.
- `urdr-xml-validate`: `xsi:type` may name `xs:NMTOKENS`, `xs:IDREFS` and
  `xs:ENTITIES` (X-04).
- `urdr-xslt`: schema-aware XSLT. `xsl:import-schema` (with a location,
  inline, or the built-in `fn` schemas), the `validation` and `type`
  attributes on the instructions that build elements, attributes and
  documents and on `xsl:source-document` and `xsl:merge-source`,
  temporary trees that keep their types, `schema-element()` and typed
  patterns at priority 0.25, `schema-attribute()` patterns, typed modes
  (with `typed="strict"` and `"lax"` reading element names as
  `schema-element()`), `input-type-annotations="strip"`, casts to QName
  and NOTATION schema types with the stylesheet's namespaces, and the
  XSLT error codes of validation (X-04).
- `urdr-xq-exec`: `urdr:validate($node, $mode)` validates a document,
  element or attribute node as XSLT does, the `urdr:construction` pragma
  sets the construction mode for its body, and the `urdr:namespaces`
  pragma adds statically known namespaces (X-04).
- `urdr-xml-validate`: `xsd::validate_constructed`, attribute nodes
  validated on their own, and `Schema::is_namespace_sensitive` (X-04).
- `urdr-xdm`: `strip_type_annotations`, an untyped view of a tree (X-04).
- `urdr-xsd-types`: an `xs:NOTATION` value casts to `xs:QName` (X-04).
- `urdr-xml-serialize`: write `"` in attribute values as `&#34;`, leave URI attributes that `escape-uri-attributes` escapes out of character maps, normalize CDATA sections, write the HTML5 DOCTYPE only before an HTML `html` element, declare SVG and MathML prefixes that attributes use, and raise `SERE0012` (fully-normalized text starting with a combining character), `SERE0015` (`>` in an HTML processing instruction) and `SEPM0016` (an invalid `doctype-public`) (X-04).
- `urdr-xslt`: support `parameter-document` on `xsl:output` and `xsl:result-document` and `use-character-maps` on `xsl:result-document`, treat a zero-length `doctype-system` or `doctype-public` as absent, give an XHTML `html` result the `xhtml` method by default, and put a space into `--` in `xsl:comment` and `?>` in `xsl:processing-instruction` instead of raising an error (X-04).
- `urdr-qt3-runner`: add `--case NAME` to `urdr-xslt30`, compare DOCTYPEs in `assert-serialization`, and grade serialization errors expected with `<error>` (X-04).
- `urdr-xq-functions`: add `urdr:analyze-string`, `fn:analyze-string` with zero-length matches allowed as in XPath 4.0, which `xsl:analyze-string` now runs on (decision `analyze-string-zero-length`, X-04).
- `urdr-xslt`: add `fn:stream-available`, true when the document is available, `TransformOptions::transformer` for `fn:transform` calls in a stylesheet, and atomize node values of `fn:transform` string options (X-04).
- `urdr-xslt`: support EXSLT's `exsl:node-set`, defer unknown extension function calls to `XTDE1425` in backwards- and forwards-compatible mode, run the `xsl:fallback` content of unknown extension instructions, and raise `XTSE0800` for a reserved namespace in `extension-element-prefixes` (X-04).
- `urdr-xslt`: a global variable whose declaration binds a variable of its own name, as in
  `<xsl:variable name="i" select="for $i in 1 to 3 return $i * 2"/>` or with a local
  `xsl:variable` inside its content, is no longer refused with `XPST0008`, and such a name
  no longer makes a false `XTDE0640` circle between two global variables (X-05).
- `urdr-xslt`: a top-level element in no namespace that `xsl:use-when` switches off is
  dropped; it was `XTSE0130` (X-05).
- `urdr-xslt`: `xsl:number` keeps every digit of a large `value`. An `xs:integer` is numbered as it is and an `xs:decimal` is rounded as a decimal; both went through `fn:number` before, which changed the digits of values past 2^53 (X-05).
- `urdr-xslt`: a result document written to a URI the stylesheet also read with `fn:doc`, `fn:document` or `fn:unparsed-text` is `XTDE1500`. It was written without an error before (X-05).
- `urdr-xslt`: an accumulator rule whose `select` always needs the accumulator's own value at the node it matches (`$value + accumulator-before('a')` in a rule of `a`) is `XTDE3400` when the stylesheet is compiled. It was found only when a value the rule computes was asked for (X-05).
- `urdr-xslt`: the EXPath `file:` functions work in a stylesheet with `input-type-annotations="strip"`. They answered that the host has no files (X-05).
- `urdr-xslt`: generate shallower code for `fn:snapshot`, so stylesheets
  that refer to it, such as through `function-lookup`, compile within the
  default stack again (X-05).
- `urdr-xslt`: a template can call the function a static variable holds: one that `fn:transform`
  returned in a static expression (it was `XPTY0004` at run time), or an inline function that
  reads another static variable (it was `XPDY0002`). The compiled stylesheet keeps the runs
  behind such variables. A stylesheet that keeps one is not kept in the compile cache, since a
  call into the run reads and stops as the request that compiled it does (decision
  `static-expressions-transform`, X-05).
- `urdr-xslt`: a static expression of a stylesheet (`use-when`, a static variable or
  parameter, a shadow attribute) can call `fn:transform`, where the host gives the
  compiler a processor (`CompileOptions::static_host`,
  `TransformHost::static_transformer`). A stylesheet that did so is not kept in the
  compile cache. Such transformations nest eight deep; deeper is `urdr:LIMT0002`
  (decision `static-expressions-transform`, X-05).
- `urdr-xslt`: a function that `fn:transform` returns with raw delivery can be called
  by the query or stylesheet that got it, and by the static expressions after the one
  that got it: the transformation's run is kept for as long as its caller lives
  (`run_kept`, `call_transform_kept`, `static_eval::evaluate_keeping`). Before, such a
  call was `XPTY0004` unless the function needed nothing of its stylesheet (X-05).
- `urdr-engine`: the `Transform` request and `fn:transform` in queries give static
  expressions the processor that runs `fn:transform` in queries, for the same user and
  within the same limits, and keep the runs behind returned functions (X-05).
- `urdr-qt3-runner`: the XSLT runner gives static expressions its processor (X-05).
- `urdr-engine`: transforms whose initial mode is `streamable="yes"` stream
  their source on the server, both documents stored in the database (read
  a few chunks at a time on one snapshot) and sent sources, instead of
  reading them whole (X-05).
- `urdr-nodestore`: `NodeStore::open_cursor` and `read_next` read a stored
  document a few chunks at a time, and `RecordEvents` turns its records
  into parser events (X-05).
- `urdr-xslt`: `Streamer::start` returns a `StreamRun` that takes parser
  events pushed one at a time (X-05).
- `urdr-xslt`: the streamability analysis treats an instruction with XSLT 1.0 behaviour as roaming and free-ranging (section 3.9.1), and a call to an `ascent` function as climbing unless its first argument is grounded, so a stylesheet that copies or navigates down from what such a function returns is `XTSE3430` (X-05).
- `urdr-xslt`: `some` and `every` may range over streamed nodes when the `satisfies` test only inspects each node (its name and attributes), an extension section 19.10 allows (X-05).
- `urdr-qt3-runner`: a collection of the XSLT 3.0 suite is found when the suite is reached through a path with `..` in it, as the default path is (X-05).
- `urdr-xslt`: add the streamability analysis of XSLT 3.0 section 19
  (`CompileOptions::streamability`), which raises `XTSE3430` for
  streamable modes, source documents, merge sources, accumulators and
  functions that are not guaranteed streamable, and `XTSE3155` (X-05).
- `urdr-xslt`: stream documents through stylesheets in bounded memory
  (X-05, decision `xslt-streaming-executor`). `stream::Streamer` runs a
  streamable mode over parser events: template rules run on the shared
  engine against a small tree of each node and its ancestors, rules that
  apply templates to the children stream them, other rules read their
  node whole, and built-in rules copy or skip events directly. A 1 GB
  document streams with a peak of under 10 MB.
- `urdr-qt3-runner`: the XSLT runner offers `streaming`, runs streamed
  sources from an initial mode through the streaming executor, and runs
  the tests that need `streaming-fallback` without the streamability
  analysis (X-05).
- `docs`: the conformance exceptions page gives the counts of the five suites as measured on
  28 Nov 2026 with the default number of threads, and says that no test case differs on one
  thread or with the option off (X-05).
- `urdr-xslt`: `current()` evaluated where there is no context item raises `XTDE1360`; before, it gave the empty sequence (X-05).
- `urdr-xslt`: `document()` with a relative reference held in a node that has no base URI raises `XTDE1162`; before, the reference was resolved against the stylesheet (decision `sent-source-base-uri`, X-05).
- `urdr-engine`, `urdr-validate-wasm`: a source document sent without a place of its own has the stylesheet's base URI, so the relative references it holds still resolve, and no document URI (X-05).
- `urdr-xml-parse`: `ParseOptions::unnamed` builds a tree whose `base_uri` is its base URI but not its document URI (X-05).
- `urdr-xml-serialize`: the `html` method asked for a version outside 1.0 to 5.0, and the `xhtml` method with such an `html-version`, raise `SESU0013` (X-05).
- `urdr-xq-update`: updating a validated tree keeps the types of the
  nodes the updates leave alone; changed nodes and their ancestors lose
  theirs (`upd:removeType`), and nodes inserted under an `xs:untyped`
  parent are untyped (`upd:setToUntyped`). Comments and processing
  instructions change no type. `urdr-xq-exec`: the copies of
  `copy … modify` are untyped whatever the construction mode, inserted
  and replacing content keeps its types under `construction preserve`,
  and renaming a processing instruction to a string ignores the default
  element namespace. The XQUTS runner is schema-aware: 741 of 742
  applicable tests pass (X-05).
- `urdr-xslt`: `fn:transform` answers `FOXT0002` when it cannot read the stylesheet or the package its options name, where it answered `FOXT0003`; `FOXT0003` stays for a transformation that fails (decision `fn-transform`, X-05).
- docs: decision `xsl-number-exact-integers` records that `xsl:number` keeps the digits of large integers (X-05).
- `urdr-xq-plan`: the static typing feature now types updating
  expressions (XQuery Update 1.0, section 4.5): `check_static_types`
  raises `XUTY0004` to `XUTY0013` and `XUTY0022` where an operand of
  `insert`, `delete`, `replace`, `rename` or `copy` may not be what the
  update needs, and `XPTY0004` for a new name that may not be a QName or
  string. A path from an `item()` now selects what it would from a node
  of any kind. The XQUTS runner offers `static-typing` and checks types
  for the tests that need it (X-05).
- `urdr-xslt`: in a validated source document, whitespace stays in an element whose type is a simple type or a complex type with simple content, whatever `xsl:strip-space` says (XSLT 3.0, section 4.4.2). `SimpleContent::of` a validated tree names those elements and `parse_validated_source` parses the document again without stripping them; `parse_source` is unchanged (X-05).
- `urdr-qt3-runner`: a source the catalog asks to validate is validated as it is written, before `xsl:strip-space` applies (X-05).
- `urdr-xslt`: `CompileOptions::xml11` and `TransformOptions::xml11` run a
  transformation by the XML 1.1 rules; an XML 1.1 namespace undeclaration
  in a stylesheet takes the prefix out of scope. The XSLT runner offers
  `XML_1.1` for the tests that need it (X-05).
- `urdr-xml-serialize`: a C0 control character in XML 1.0 output is
  `SERE0006`; with `version="1.1"` it is written as a character reference (X-05).
- `urdr-xslt`: fix about 100 more XSLT 3.0 conformance tests (X-04): copies
  made by `xsl:copy-of` are new nodes, references to the XSLT functions and
  `function-lookup` work, simple content merges adjacent text, sort keys see
  the sorted item's focus, `lang` and `case-order` pick a collation, static
  declarations across imports follow import precedence, and engine errors
  map to the XSLT error codes.
- `urdr-xq-exec`: `$seq[$i]` with a numeric variable takes the item directly,
  so loops over positions are linear; copies of a document node keep its
  unparsed entities (X-04).
- `urdr-xslt`: fix about 40 more XSLT 3.0 conformance tests (X-04): static
  checks for accumulators, key collations, mode accumulators, unknown
  instructions, `xsl:context-item` and patterns; `key()`, `document()` and
  grouping errors; nested `xsl:result-document`; `regex-group()` in templates
  called from `xsl:matching-substring`; typed modes; and XSLT 1.0 behaviour
  for `xsl:value-of` separators and keys.
- `urdr-xslt`: `xsl:merge-key` honours `lang` and `case-order` as
  `xsl:sort` does; keys index namespace nodes when their pattern can match
  one; a computed attribute name with the prefix `xmlns` and a
  `namespace` gets another prefix; static parameters are converted to
  their `as` type, with `XTDE0700` when none is supplied and the type
  needs one and `XTDE0050` when the default does not match (X-05).
- `urdr-xslt`: with XSLT 1.0 behaviour, attribute value templates,
  variable values and sort keys use the first item of a sequence (X-05).
- `urdr-xq-exec`: in XPath 1.0 compatibility mode, `to` takes the first
  item of each operand and `subsequence` converts its arguments to
  numbers (X-05).
- `urdr-xq-functions`: `round` and `round-half-to-even` with a precision
  round the exact value of a double or float (X-05).
- `urdr-qt3-runner`: the XSLT 3.0 runner gives stylesheets the
  environment's collections (X-05).
- `urdr-xslt`: an `xsl:result-document` format that no `xsl:output`
  declares is `XTDE1460` even when the result is not serialized, and
  statically when the format is fixed; a used package keeps its named
  output definitions for its own result documents (X-05).
- `urdr-xslt`: a template rule in `xsl:override` with `mode="#all"` is
  `XTSE3440`, and one that uses `xsl:apply-imports` is `XTSE3460` (X-05).
- `urdr-xq-exec`: a `for` loop that is divided between threads and gets through its turns no faster than one thread goes back to one thread. A loop whose every turn reads a document (or takes another step that is done once for a run) had its threads run one at a time with a sleep and a wake between them: 1.0 s on one thread, 1.4 s on two and 1.8 s on four for a test of the XSLT 3.0 suite, now 1.00 / 1.06 / 1.06 s. A divided loop that lasts is timed, tried on the thread that came to it for two milliseconds, and timed again; if it was no faster divided both times, the helpers leave and the loop is not divided again in the run. No result depends on the times (decision `values-per-thread`, step 5; the back-off of `query-cores`).
- `urdr-xq-analyze`: analyzing a query takes about a tenth of the stack per
  nesting level in a debug build (2 to 4 KB instead of 27 to 40 KB), so
  deeply nested XQuery, such as what XSLT compiles to, is analyzed on a
  2 MiB test thread, and the deepest query the parser accepts takes
  1.4 MiB at most instead of 14.9 MiB (P0-10b).
- `urdr-xq-exec`: what a built-in function does with each argument (cast
  an untyped value, check for a string, keep it) is worked out once per
  function instead of being searched for by name in the type catalog on
  every call, and an argument that is one value is passed without a
  stream of items. A call such as `abs($i)` takes about 2,900 CPU
  instructions instead of about 4,100. Results and errors are unchanged
  (performance review finding Q4, stage 3).
- `urdr-xq-functions`: `BuiltinFunction::index` gives a function's
  position in `FUNCTIONS`, for tables with one entry per function.
- `urdr-xq-exec`: a call of a declared function in the content of an
  element or document constructor builds what the function's body
  constructs straight into that node, instead of building each node as a
  tree of its own and copying it in. This is for a function that declares
  no result type, and also for a dynamic call of a named reference to one
  (`local:row#1`). The nodes, their namespaces and the errors are those
  of the copy; where a body gives an item that cannot be added and raises
  an error of its own later, the first of the two is now the one
  reported. An element made by a function called inside its parent takes
  about 9,300 CPU instructions instead of about 20,800, a node copied by
  the identity stylesheet about 12,000 instead of about 19,300, and a
  node given to a template that makes an element about 18,700 instead of
  about 28,800; `urdr-evalbench` has the first as the case
  `construct-call` (performance review finding Q4, stage 4).
- `urdr-xq-exec`: the tables that hold the types of a constructed tree under `construction preserve` hash a node key with two multiplications instead of the keyed hash of the standard library, starting from a seed drawn once per process. An element built inside its parent costs about 9% fewer instructions, one built on its own about 2% fewer. Nothing a query gives changes (follows P1-05).
- `urdr-xq-exec`: a copy of a subtree no longer asks every element for its in-scope namespaces. Under `copy-namespaces preserve`, an element below the copied one that declares no namespace of its own (`TreeSource::declares_namespaces`) has its parent's, which the copy of its parent already has, and is opened without a declaration. The values of text nodes, attributes, comments and processing instructions are read where the tree keeps them (`TreeSource::string_value_ref`). Under `construction preserve` the typed value of a copied node is read only when the node is typed; for an untyped element that was the text of its whole subtree, at every level of the copy. No copy changes.
- `urdr-xq-exec`: `xsl:copy` of an element no longer makes a namespace node for each namespace of the element it copies. A call of `urdr:in-scope-namespaces` written in the content of an element constructor gives its bindings straight to the new element, in the same order and with the same errors as before. One TEI stylesheet (`odd2odd`) runs in 828 ms where it took 896 ms on one thread, and in 692 ms where it took 732 ms on four; an identity transformation of a 20 MB document in 133 ms where it took 145 ms. The results are the same bytes.
- `urdr-xq-exec`: `xsl:copy-of` copies each node once where it copied it twice. `base transform with {}` written in the content of a constructor gave a copy of each node as a tree of its own, which the constructor then copied again; the node is now copied straight into the node being built, with the same namespaces, types, ID properties, base URIs and errors under every construction mode. One TEI stylesheet (`odd2odd`) runs in 698 ms where it took 804 ms on one thread, and in 480 ms where it took 550 ms on four; another (`odd2relax`) in 588 ms where it took 635 ms on one thread. The results are the same bytes.
- `urdr-xq-exec`: what queries need to use several cores by default
  (decision `query-cores`; no host asks for cores yet). A host can give
  all its queries one count of the threads they may start together
  (`DynamicContext::shared_cores`), and `default_cores()` is the number
  a host takes when it was told none: the machine's cores, at most
  four. The threads of a query share the filter indexes they build; a
  query that built one on every new thread took 4.4 s on four threads
  and 2.5 s on one, and now takes 2.5 s on four (follows P1-05).
- `urdr-xdm`: a loop that runs under the cores option writes its place
  out only when a tree is made in it. One thread with the option on paid
  6% on a stylesheet of small templates and now pays 1.5%.
- `urdr-xslt`: `TransformOptions::cores` and `shared_cores` pass the
  option to a transformation. `None`, the default, runs it as before.
- `urdr-engine`: a query or transformation runs the turns of a long loop on several cores: the machine's cores, at most four, unless `QueryLimits::cores` says otherwise (decision `query-cores`, step 6). The result is the same bytes for every number. All queries of an engine share one count of threads (`Engine::with_query_helper_threads`, one per core by default); a query that finds none free runs on the threads it has. A streamed transformation stays on one thread.
- `urdr-server`: `[limits] query_cores` (`--max-query-cores`; 0, the default, for the machine's cores up to 4; 1 for one thread) and `[limits] query_helper_threads` (`--max-query-helper-threads`; one per core by default, 0 for none). Each thread may hold `query_memory`, so all queries together can hold (`running_queries` + `query_helper_threads`) x `query_memory`.
- `urdr-compare`: `urdr-xslt-run` lets a transformation use the threads the server gives one (the machine's cores, at most four) unless `--cores N` says otherwise; `--cores 0` is one thread with no loop divided.
- `urdr-protocol`: protocol 1.16. `Execute` and `Transform` take `cores`, the most threads this request runs the turns of its loops on (decision `query-cores`, step 6). 0 is the server's number; a request can ask for fewer threads, never for more, and the result is the same for every number. In every tool: `\cores N` in `urdr shell`, `Query::cores` and `Transform::cores` in `urdr-client`, `cores` in the TypeScript client's query and transform options, `"cores"` in the body of `POST /v1/query` and `POST /v1/transform`. Studio follows in its own pull request.
- `urdr-qt3-runner`: the conformance runners (`urdr-qt3`, `urdr-xslt30`, `urdr-xquts`, `urdr-xqftts`) run the query or transformation of each test on as many threads as a server will use when nobody set a number: the machine's cores, at most four (decision `query-cores`, step 6). `--cores N` sets another number and `--cores 0` turns the option off. Every report names the number.
- `urdr-xq-exec`: `$s[current()]` in a stylesheet takes the item at that position directly instead of testing every item of `$s`. A filter of a variable by a conditional whose condition and branches read nothing of the focus is evaluated once, as `$s[$i]` already was; XSLT writes `current()` as such a conditional. Sorting 20,000 numbers by `$s[current()]` takes 0.1 s where it took 84 s, and 5,000 take 20 ms where they took 5.2 s. The results are the same bytes.
- `urdr-xq-exec`: a call of a declared function binds an argument and
  computes a body that are one value without a stream of items, passes a
  single value that already has the declared type without converting
  it, and is itself computed as one value where the function can give at
  most one item. `$v instance of T`, `exists($v)`, `empty($v)` and a
  conditional used as a condition answer without a stream. A declared
  call takes about 2,100 CPU instructions instead of about 2,900, and a
  node copied by the identity stylesheet about 17,300 instead of about
  21,100. Results and errors are unchanged (performance review finding
  Q4, stage 3).
- `urdr-xq-exec`: a host may let a query use several threads
  (`DynamicContext::cores`, off by default; decision `query-cores`).
  The turns of a `for` loop over a variable's value, which is how the
  XSLT processor writes `xsl:apply-templates` and `xsl:for-each`, then
  run on up to that many threads when they take long enough. The items,
  the traces and messages with their order, the error of a query that
  fails, the names `fn:generate-id` gives and the order of nodes are the
  same for every number of threads at every run. The TEI Lite guidelines
  to HTML take 5.6 s on one thread and 2.8 s on four. No tool or server
  setting asks for it yet (follows P1-05).
- `urdr-xq-functions`: a regular expression one thread compiled is not
  compiled again by another thread.
- `urdr-xq-exec`: a turn of a divided loop that calls `fn:doc` or `fn:doc-available` for a document the query has already read no longer waits for the turns before it. The host says so through the new `AvailableDocuments::doc_at_hand`, which the engine answers for the documents read before the run and those read since by a computed address or from outside the database. A loop of 6,000 turns that each look a value up in one stored document named by a computed address takes 1.8 s instead of 5.4 s on four cores; one core and the result are unchanged. The first read of each document still waits its turn.
- `urdr-xq-exec`: a name test and the result builder no longer compare the namespace or prefix of a name in no namespace byte for byte (`QName::in_namespace` in `urdr-xdm`). Comparing two empty strings that way takes about 100 ns on processors with AVX-512 under glibc when one of them is the program's `""`, and it happened for every element copied or built. Copying a 20 MB document in no namespace through a stylesheet takes 140 ms instead of 203 ms there, and the TEI stylesheets are 2 to 4% faster. Results do not change.
- `urdr-bench`: `urdr-evalbench` measures the work the query evaluator does
  per item (a loop turn, a function call, a constructed element, a node on
  a path, a node through an XSLT template), and
  `scripts/evalbench-instructions.sh` counts it in CPU instructions, which
  are the same on every run. Both are run by hand, before and after a
  change to the evaluator (performance review finding Q4).
- `urdr-xq-exec`: every value that goes from one thread of a query to
  another goes in the form that crosses threads and is read there as a
  value of that thread (decision `values-per-thread`, step 3; follows
  P1-05): the items, variables and dynamic context of a divided loop,
  what its turns give, the tables a run shares, kept runs and function
  items. Results do not change. A run that one thread works on fills the
  shared tables only when its first loop is divided or when it is kept.
  `evaluate_kept` takes the `DynamicContext` by value, and
  `RaisedError::value` is a `SentSequence`.
- `urdr-xdm`: `FunctionBody` and `SentFunction` (a function item's body
  says how it crosses threads), `Sending` and `Reading` (what a value
  holds in several places is sent once), `Crossed` (a thread sends and
  reads a long sequence once), and `SentNode` compares, hashes and
  orders as its node does.
- `urdr-xq-update`: `SentUpdates`, a pending update list in the form
  that crosses threads.
- `urdr-xdm`: a large map that comes from another thread is read where it is kept. A thread that helps with a divided loop no longer makes a whole map of its own of the table of an `xsl:key` or of the places an `xsl:number` counts: it finds a key in a table of places that is made once for all threads, and makes a value of an entry when it first reads it. Numbering 47,000 nodes takes 534 / 384 / 269 ms on one / two / four threads (538 / 402 / 292 before), the comparison that looks references up by key 117 / 105 / 100 (117 / 112 / 103 before). Follows P1-05 (decision `values-per-thread`).
- `urdr-xq-exec`: the list that holds the variables of nested calls of declared functions takes the memory of a list an earlier call has grown, where it was moved to a larger block again and again as the calls nested. A transformation with many templates runs about 2% fewer instructions (TEI Lite guidelines to HTML: 2.2%). A query keeps up to sixteen such lists of up to 4,096 slots (2.6 MB at the very most), empty, for as long as it runs. No result changes.
- `urdr-xq-exec`: in a `for` loop that is divided between threads, the thread that came to the loop keeps doing its share of the turns. Before, it stopped running turns once a helper was ahead of it and only waited for one turn after another, so a loop on two threads was run by one, with a wake for every turn: two of the ten comparison stylesheets took 1.7 and 2.7 times as long on two threads as on one. The threads also take short turns in runs, one hand-over for a run. On two threads TEI to HTML goes from 4254 ms to 2775 ms, `odd2relax` from 758 to 464, `keys` from 204 to 115 and `number` from 1498 to 616; results do not change (decision `values-per-thread`, step 5).
- `urdr-xq-exec`: a function item made in one query run and called in
  another, as a query can get one from `fn:transform` with raw delivery,
  no longer runs whichever declared function of the calling query has the
  same number. A named reference to a declared function of another run,
  and an inline function that calls a declared function or reads a global
  variable of its program, now raise `XPTY0004` ("the function item
  belongs to another query") when called; an inline function that needs
  nothing of its program is called as before.
- `urdr-xq-exec`: two tests for mistakes the suite let through when they were planted in the code (the last check of decision `query-cores`): a run of N threads starts N - 1, and a key index one thread built over one sequence does not answer another thread's filter over another sequence. No code changes.
- `urdr-xslt`: a compiled stylesheet keeps the values of its static
  variables and parameters in the form that crosses threads
  (`Stylesheet::statics` is a `static_eval::KeptStatics`), and each run
  reads them as values of its own thread (decision `values-per-thread`,
  step 3; follows P1-05). The messages of a transformation wait in that
  form too, and a source read again with other whitespace rules is kept
  as its tree. Results do not change.
- `urdr-engine`: the documents a query reads from files or reads late,
  the nodes its index scans and full-text searches found, and the items
  of a result that wait for the caller are kept in the form that crosses
  threads.
- `urdr-qt3-runner`: the documents and collections of a test
  environment are kept in the form that crosses threads
  (`Available::documents`, `Available::collections`).
- `urdr-xq-exec`: the check for cancelling and the time limit, which a query makes at every node
  it visits and every turn of a loop, no longer uses an addition that locks. A reservation of a
  query without a memory limit holds no share in the interrupt. No result changes (follows
  P1-05).
- `urdr-xq-exec`: the function items of a kept run (`evaluate_kept`) can
  be called from any thread, also from several at once, and a `KeptRun`
  can be sent to another thread; before, a call from another thread was
  `XPTY0004`. Each thread has a state of its own for the run, and a
  variable or a result of a `memo` function has one value for all of
  them. The second step toward a query that uses several cores (decision
  `query-cores`; follows P1-05).
- `urdr-engine`: an administrator can set the most threads one query or transformation may use while the server runs (decision `kept-limits`). It holds for every request that starts afterwards, and the server keeps it in `databases/#settings/limits.json`. A number in `urdr.toml` (`[limits] query_cores`) or on the command line (`--max-query-cores`), other than 0, holds over it. The count of threads for all queries together is not changed. Protocol 1.17 adds `ManageLimits` and `LimitsState`; in every tool: `\\max-query-cores [N|default]` in `urdr shell`, `limits`, `set_query_cores` and `forget_query_cores` in `urdr-client`, `limits`, `setQueryCores` and `forgetQueryCores` in the TypeScript client. Studio follows in its own pull request.
- `urdr-xq-exec`: a host can keep a run that has ended, so that the function items it made can still be called. `evaluate_kept(plan, context)` gives the result and a `KeptRun`; while that lives, a call of a declared function, an inline function, or a partial application or coerced item of one, from any run on the same thread, runs inside the kept run, with its dynamic context and its global variables as they are. `Transformer::transform_kept`, which the evaluator now calls for `fn:transform`, lets an XSLT processor hand the run of a transformation with raw delivery to the calling run; its default is `transform` with nothing kept, so nothing changes until a processor uses it. An inline function of a run that is gone, called in the caller's program, no longer shares that program's tables kept by operator address.
- `urdr-xq-exec`: the threads that help with the divided loops of a run
  live as long as the evaluation, not as long as one loop (decision
  `values-per-thread`, step 4; follows P1-05). A helper reads the run's
  dynamic context, its global variables and its `memo` results once and
  keeps the indexes it builds, and a loop that is divided starts a
  thread only when none is free. The helpers end when the evaluation
  does; a kept run has none waiting. Results do not change.
- `urdr-xq-exec`: a host can take threads for work it does for a query, such as reading a large document on several threads, under the same two numbers that hold for a query's loops. `lend_threads` lends them inside `AvailableDocuments::doc`, no more than the run's own cores and the host's count over all queries leave free, and `SharedCores::lend` lends them outside a run. Neither waits for a thread, and they are given back when the `Lent` value is dropped. Nothing uses them yet.
- `urdr-xq-exec`: a call of a built-in function that the function library answers from its arguments alone makes no list for each argument and none for a result of one item, and is a single value where one is asked for (`abs($i) + 1`) if its result type allows one item at most. The functions the evaluator answers itself, XPath 1.0 compatibility mode and language versions before 3.1 go the way they went. No call answers differently.
- `urdr-xq-functions`: the library remembers which of its parts answered a function of the `fn` namespace called with a number of arguments, and asks that part first the next time, where it compared the name with the names of every part before it on each call.
- `urdr-xq-exec`: `set_thread_stack(bytes)` lets a thread say how much stack it has. On such a thread the evaluator measures the stack at each function call instead of counting to 200: a query may nest its calls as deeply as the stack allows, and stops with `urdr:LIMT0002` before the stack overflows, whatever one level costs. A thread that says nothing keeps the count (decision of 26 Nov 2026 on the nested call limit).
- `urdr-xq-exec`: `try` with its `catch` clauses, `typeswitch`, `some` and `every`, map constructors, document constructors and an expression under a default collation of its own run from prepared steps inside a function body, where they were kept as operators of the old way. A function whose body is one of them is now run from steps. A call of a function with a `try`, a `typeswitch`, a quantifier and a map costs 16% fewer instructions, and the TEI transformation 1.3% fewer. The answers, the errors and the nesting of calls are those of the old way (follows P1-05).
- `urdr-xq-exec`: an error that stops a query (`urdr:LIMT0001`, the time limit, a cancellation) names the expression where it was found. Where the value of a call or of a `try` was collected, the old way named the collecting expression around it instead, and function bodies run from prepared steps named the first place since they came in, so the two differed there.
- `urdr-bench`: `urdr-evalbench` has the case `guarded`, a call of a declared function with `try`, `typeswitch`, `some` and a map.
- `urdr-xdm`: `TreeSource::each_in_scope_namespace` gives a visitor the namespace bindings of an element without a list of them, and `NodeHandle::each_declared_namespace` the bindings a copy declares. The default builds the list as before; a tree that can walk its bindings overrides it. `urdr-xq-exec` copies the bindings of an element for `xsl:copy` through it. Nothing changes in what is copied. An element under construction shares the strings of the bindings it inherits or is given again instead of making them anew: for the TEI stylesheet `odd2odd` the two together are 490,000 allocations of 4.26 million fewer (counted with DHAT).
- `urdr-xdm`: a value counts for its thread, not in counts all threads
  share (decision `values-per-thread`, step 5; follows P1-05). A thread
  holds a tree once (`LocalTree`) and its node handles count that hold;
  `NodeHandle::other` and `LocalTree::node` give another node of the
  tree, and `NodeHandle::of` a node of a tree by the hold the thread
  already has. The storage of a sequence, a map and an array, and a
  function item with its body (`FunctionItem::new` takes an
  `Rc<dyn FunctionBody>`), are held by counts of the thread too.
  `NodeHandle`, and so every item, sequence, map, array and function
  item, is no longer `Send` or `Sync`: to another thread a value goes
  in the sent form. `ThreadBound` and the check build with
  `--cfg urdr_local_values` are gone. Measured on ten stylesheets, a
  transformation is up to 13% faster on one thread, and on four threads
  nine of the ten are now level with one thread or faster (TEI to HTML
  2.6 times, `odd2relax` 1.9 times). Results do not change.
- `urdr-xq-exec`: the threads of a divided loop no longer do the same work several times. A thread that comes to a call of a `memo` function another thread is computing (the table of a key, the places an `xsl:number` counts) waits for that result instead of computing it again, and a thread that helps with a loop is sent the variables its turns read, not every variable of the call. Numbering 47,000 nodes takes 550 / 414 / 286 ms on one / two / four threads (566 / 445 / 364 before), grouping 191,000 nodes 950 / 873 / 819 (953 / 929 / 879 before). Follows P1-05 (decision `values-per-thread`).
- `urdr-xq-exec`: a divided loop whose threads work one at a time goes back to one thread. A loop over a collection of files that reads a file at the start of every turn ran its turns one after the other on several threads, each on a different processor, and took up to a quarter longer than on one thread. While the pace of a divided loop is measured, the time its threads work is now added up, and a loop whose threads worked for less than five quarters of the stretch between them goes on alone without a trial. A loop over 8,450 files takes 9.7 / 9.5 / 9.7 s on one / two / four threads (9.6 / 10.7 / 12.0 before). Follows P1-05 (decisions `query-cores`, `values-per-thread`).
- `urdr-xq-exec`: axis steps with their predicates, paths, filters and references to global variables run from prepared steps inside the body of a declared function, where they were run the old way with their variables bound for them on every visit. A transformation with many templates runs about 8% fewer instructions (TEI Lite guidelines to HTML: 8.6%). A path or a filter that a table of the values compared may answer (a predicate `=`) and a filter of a variable by a position computed once keep the old way. No result changes.
- `urdr-bench`: `urdr-evalbench` has the case `paths`, a call of a declared function with paths, axis steps and predicates.
- `urdr-xq-plan`: lowering a query takes far less stack per nesting level.
  The deepest query the parser accepts is planned with 0.6 MB of stack
  instead of 3.2 MB, which overflowed a default thread's stack (2 MB
  instead of 28.6 MB in a debug build), and deeply nested XQuery compiled
  from XSLT has room (P1-02).
- `urdr-xq-exec`: the body of a declared function is prepared once, the first time it is called, and runs from its prepared form (performance review finding Q4, stage 6, first step). Each operator becomes a step that knows its operands, every local variable has a numbered place in the frame of a call, the items of a sequence are handed on to whoever takes them instead of pulled through a stream, and a body called in the content of a node constructor is built straight into the open node. An operator that has no step yet runs as before, inside the prepared body. Only function bodies run this way so far, and only under the 3.1 rules without XPath 1.0 compatibility mode. A template of a stylesheet costs about 29% fewer instructions and a call from one function to another about a third fewer. No value, error, place of an error or count against the memory limit changes. `DynamicContext::old_evaluation` runs every body the old way, for as long as both ways exist.
- `urdr-xq-plan`: `UserFunction::kept` (`Kept`) is a slot in which an evaluator keeps what it prepared for a function, shared by every run of the plan. A copy of a function starts without it.
- `urdr-xq-exec`: a value of one atomic value becomes the text of an attribute or a text node without a list to join.
- `urdr-bench`: `urdr-evalbench` has the case `recursion` (a function that calls itself, counted per call) and the option `--old`, which runs the query cases with `old_evaluation`; `scripts/evalbench-instructions.sh` takes `OLD=1` for it.
- `urdr-xq-exec`: the body of a query runs from prepared steps, as the bodies of its functions do, when the host runs it to its end (`evaluate_to_sequence`, `evaluate_updating`, `evaluate_kept`). A loop in the body of a query costs 20% fewer instructions for each turn, a call of a function from it 20% fewer. No result changes.
- `urdr-engine`: a large document the server parses for a query or a transformation is read in parts on several threads (decision `read-on-threads`): a file or a fetched document `fn:doc` asks for, the source sent with a transformation, and a stored source read again with the stylesheet's `xsl:strip-space` rules, from half a megabyte up. The threads count under the query's cores and the server's helper threads, are never waited for and are given back when the document is read. The document is the same on every number of threads. `urdr-xslt-run` reads the documents a stylesheet asks for the same way. `urdr_xml_parse::divide::threads_for` says how many threads a document of a length can use.
- `urdr-engine`: a loop whose turns each open a document of their own, at an address the turn computes, reads and works on them on several threads at once, for stored documents and for files (`file:`); documents fetched from a host are still asked for one turn after the other (decision `late-reads`, "Several at once"). A loop of 120 turns that each open a stored document takes 0.12 s on four threads instead of 0.50 s, and what it took on one. **Document order changes** for documents opened while a query runs: they stand by their address (`dict/c/10.xml` before `dict/c/2.xml`), not in the order they were first opened, so a union or a path over several of them gives them in that order; a `for` loop keeps its own. The evaluator asks the host whether it may call `fn:doc` for an address beside earlier turns (`AvailableDocuments::doc_out_of_turn`, `false` by default); `urdr-xdm` has `Place::named` and `TreeMark::at` for a tree placed by a name, and `urdr-nodestore` `StoredDocument::at`.
- `urdr-xq-exec`: the state of a running query is split into what one
  thread has to itself and what all threads of a run share, the first
  step toward a query that uses several cores (decision `query-cores`).
  One thread still evaluates a query and nothing a query gives changes
  (follows P1-05).
- `urdr-engine`: a key expression of a range index whose function calls itself without end stops with `urdr:INDX0001` instead of overflowing the stack, which aborted the whole server (199 levels did it in a release build). The database's thread and the helper threads of an index build (`urdr-index`, `pipeline::HELPER_STACK`) have the 16 MiB the query threads have and say so to the evaluator. `urdr-xq-exec`: a thread that calls `set_thread_stack` again keeps where its stack begins.
- `urdr-xdm`: the form a value takes to cross threads (`SentNode`, `SentItem`, `SentSequence`, `SentMap`, `SentArray`; `to_sent` and `to_local`), the first step of decision `values-per-thread`: shared reference counts made a query slower on four threads than on one. `TreeSource::namespace_owner` gives the element as a `SentNode`, and `NodeHandle::namespace_owner` the handle itself. A check build with `--cfg urdr_local_values` lists where a value still crosses threads. No behaviour changes.
- `urdr-server`: the threads that run queries say what stack they have (`urdr_server::runtime`, 16 MiB), so the limit on nested function calls is measured there instead of counted to 200. A query or stylesheet may recurse as deeply as the stack allows (about 1,200 levels of a plain recursive function, where it was 200), and one that recurses without end stops with `urdr:LIMT0002` whatever one level costs. `urdr_engine::set_thread_stack` does the same for a program that embeds the engine; `urdr-xslt-run` and `urdr-evalbench` say it for their threads (decision of 26 Nov 2026 on the nested call limit).
- `urdr-xq-exec`: an operand, a FLWOR `return` or a `let` that is a
  literal, a variable of one item, the context item, an addition or a
  unary minus is computed directly instead of through a stream of items,
  and two integers skip the general numeric promotion. A loop turn such as
  `for $i in 1 to N return $i + 1` takes about 1,100 CPU instructions
  instead of about 3,000 and one allocation instead of six; a call of a
  declared function takes about 2,900 instead of about 4,600. Results and
  errors are unchanged (performance review finding Q4, stage 1).
- `urdr-xq-exec`: sorting (`order by`, and `xsl:sort` through it) keeps a short hint of the first key beside each row (the first eight bytes of a string under the codepoint collation, a double, or an integer of 64 bits) and reads the keys only where the hints do not settle the order. A sort of 20 MB of dictionary lemmas takes about a tenth less time. It also asks once how two keys stand to each other, where it asked `lt` and then `gt` (new `ordering` in `urdr-xsd-types` and `ordering_with` in `urdr-xq-functions`). Results and errors do not change.
- Studio: a query or stylesheet tab has a **Cores** picker next to Timeout (Auto, 1, 2, 4), which asks the server to run the tab on at most that many processor cores (`Execute.cores` and `Transform.cores`, protocol 1.16). Auto leaves it to the server; the tab keeps its choice.
- Studio: **Settings › Limits** lets an administrator set the cores one query or stylesheet may use on the server (protocol 1.17, decision `kept-limits`): Default, or 1 to 64. It holds at once for everyone and the server keeps it. A number of the server's configuration is shown without a picker, since it can only be changed there.
- `urdr-xq-exec`: in a `for` loop that is divided between threads, a run of turns now takes about two milliseconds: each thread times the runs it ends and the next runs get as many turns as fit. Before, a run was sized by checks of the stop signal, which made runs of a tenth of a millisecond where a turn makes few checks, and the threads spent their time handing over. A result of a `memo` function that made no tree, wrote nothing and was little work is kept by the thread that computed it instead of in the run's locked table (`xsl:number level="multiple"` keeps tens of thousands of them). The `number` comparison stylesheet goes from 558 / 616 / 520 ms on one / two / four threads to 530 / 442 / 357, and none of the ten is slower on two or four threads than on one; results do not change, and whether a loop is divided still depends on no clock (decision `values-per-thread`, step 5).
- `urdr-xdm`: a tree made inside a `Place` scope gets a place in the
  query (which divided piece of work, which turn, which tree of the
  turn), and the order of trees and `fn:generate-id` come from places,
  so that they will be the same at every run when a query uses several
  cores (decision `query-cores`, "the same on every run"). `TreeMark`
  holds a tree's number and place; parsed, constructed, validated and
  untyped trees keep one. Nothing enters a scope yet, so every number,
  order and name is what it was (follows P1-05).
- `urdr-xq-exec`: a condition (`if`, `and`, `or`, `where`, a quantifier,
  a window's `when`, a predicate that is never a number) gets its truth
  value from a comparison, a forward step or an operator of one item
  without a stream of items; a general comparison takes a literal right
  side as it is and reads a left side such as `@id` straight from its
  axis; and the table that says whether a predicate reads `last()` uses a
  hash of one multiplication. An element tested with `[@id]` takes about
  1,200 CPU instructions instead of about 6,100, and one tested with
  `[@id = 'x']` about 1,600 instead of about 3,800. Results and errors
  are unchanged, with the exception below (performance review finding Q4,
  stage 2).
- `urdr-xq-exec`: `fn:not` and `fn:boolean` read their argument as far
  as `if` does instead of computing and holding all of it first, so
  `not(//entry)` stops at the first entry. An error behind the first
  node of such an argument (`not((<a/>, 1 idiv 0))`) is no longer raised.
- `urdr-xq-plan`: `//x[p]` becomes `descendant::x[p]` also when `p` gives
  only nodes (`[@id]`, `[author/name]`) and does not ask for the position
  or the size, as it already did for a boolean `p`, so those nodes are no
  longer walked twice.
- `urdr-xq-exec`: a union of steps such as `@* | * | text() | comment()` walks the attributes and the children of the context node once and sorts nothing, where each step walked them again and each `|` sorted what it got. The nodes and their order are the same. One TEI stylesheet (`odd2odd`) runs in 722 ms where it took 800 ms on one thread, another (`odd2relax`) in 583 ms where it took 636 ms. The results are the same bytes.
- `urdr-xq-exec`: a value of no item or one item is no longer put into a
  list where it is wanted as a sequence: an argument of a declared
  function, the value of a function body, a `let`, the body of `try` and
  the value of a map entry (performance review finding Q4, stage 5).
  Results, errors and the memory limit are unchanged.
- `urdr-xq-exec`: a single value is passed on without a stream in more places. A conditional, the body of `try` and the code of a module hand on the value of their part where a whole value is asked for (`eval::few`). Comparisons, `and`, `or`, quantified expressions, `instance of`, `||`, a map constructor, `position()`, `last()`, a global variable of one item, `fn:not`, `fn:boolean`, and `fn:exists`, `fn:empty` and `fn:count` of a local variable are single values (`eval::single`). A condition that is a call of a built-in function of one item or of a declared function reads the result where it is. A `let` and a map entry whose value is a variable take the variable's sequence itself. A general comparison computes a single right side as one value and compares an atomic value on the left without a list. No value, error or count against the memory limit changes.
- `urdr-xq-exec`: a join written with a path, such as `for $p in $d/person return $d/order[@buyer = $p/@id]`, or with `where`, such as `for $p in $d/person, $o in $d/order where $o/@buyer = $p/@id`, no longer walks the inner path once for every outer item. When a filter or a step with a predicate runs again and nothing its input reads has changed (the same context node, the same variables), the evaluator keeps the input's nodes and answers the predicate from a hash table of their keys, as it already did for a sequence held in a variable. A join of 4,000 by 4,000 nodes takes about 20 milliseconds instead of 22 seconds; stored documents and index scans are covered too. A lookup that stops at its first match (`exists(...)`, `(...)[1]`) gets its table only once the query has read as much of the input as building it would, so reading the start of a long input stays cheap. Results and errors stay exactly those of testing each node: inputs that make new nodes, have side effects or count positions are never kept.
- `urdr-xq-plan`: `repeatable` says which inputs give the same items again and what they read, `FunctionFacts` works out once per program what each declared function does (also for functions that call each other), and lowering moves a join condition from a `where` into the `for` it tests where that cannot change the result. `keyed_predicate` now takes the `FunctionFacts`.
- `urdr-xslt`: `xsl:key` lookups use an index built once per tree instead of
  reading the whole tree on every `key()` call (X-02). TEI's ODD stylesheets
  (`odd2odd.xsl` on TEI Lite) finish in about 24 seconds instead of not
  finishing in ten minutes.
- `docs`: refresh the user guide to `main` at `56c25e4`: the limit on
  nested function calls (measured on the stack, about 1,200 levels, where
  it was a count of 200), runaway range index keys stopping with
  `urdr:INDX0001`, the document cache in the server's memory plan, and
  the 27 Nov nightly benchmark and QT3 pass rates.
- `studio`: a new start screen (decision `studio-start`). The ink keeps
  the left half and the login the right half, with the saved servers as
  tabs, Address beside Server label and User beside Password. The offline
  and desktop apps list the latest projects above the login, fold the
  login away while no saved server answers, and can hide the projects for
  a detailed list of servers.
- `studio`: Edit and Manage modes (decision `studio-modes`). Edit
  hides Logs, Settings › Server, Home's Server band and activity, and New
  database, Back up and Compact in Browse; anyone who manages something
  gets an Edit / Manage switch in the title bar, remembered per server,
  and Search Studio still opens a Manage page, switching with a way back.
  Home shows the latest projects in up to two rows when logged in too, and
  writers defer a collection's value index from Browse.
- CI: Urðr Studio's browser tests no longer run on pull request pushes; they
  run on merges to `main` that change Studio, the client, the protocol or the
  crates Studio talks to, with the `ci: typescript`
  label, and on demand from the new `studio-e2e.yml` workflow (decision
  `studio-e2e-scope`).
- CI: stop tracking Python bytecode caches (`__pycache__/`), two of which
  were committed by mistake.
- CI: pull requests skip each crate's tests, the QT3 and XSLT 3.0 reports
  and the TypeScript job when the same code already passed on the pull
  request or on `main`; a new push also cancels older runs of the extra
  label checks (decision `ci-skip-passed`, `docs/ci.md`).
- `studio`: close the open project from its right-click menu in the title bar, the project panel and the Projects page; a new project asks whether to keep its files in a folder on the computer or in the browser; New file picks its kind from a segmented control under a full-width name; Save to project is a save icon; an empty project's Add databases… is a link in its sentence.
- `studio`: drop files or folders anywhere on a collection's table in Browse to upload them; the Logs page keeps Studio, Server and Metrics in place at the right; Metrics shows its figures as cards, with failed requests in each bar; Begin transaction moves into the Query toolbar's … menu.
- `studio`: a full-window marbled screen with changing lines while Studio checks a kept login, with the login sliding in beside it; on large screens the marbled ink shows more shapes instead of larger ones; design mode's stand-in server no longer reports `XPST0003` for a comment ending in `:)`.
- `studio`: New file, the tab bar's + and a new New document in Browse offer the same kinds: XQuery, XPath, XML, XSLT and schemas (RELAX NG, Schematron, XML Schema), each from a small skeleton; + opens XPath tabs too, and the status line's language picker offers XPath 3.1; the tab bar shows small chevrons at either end while its tabs scroll.
- `studio`: Run, Save and Cancel keep their shortcuts in their tooltips instead of on the button; in-sentence links show only their colour; Upload in Browse stores the picked files again (it stored none after the last change).
- `urdr-xml-validate`: an XSD whose documents import each other, such as the
  TEI's `tei_all.xsd`, now loads in the browser and the VS Code extension,
  whose resolvers parse a document again each time it is named. A document
  named twice is recognised by its base URI, instead of the cycle being
  followed until "includes and imports nested more than 64 documents deep"
  (SCHM0001).
- `docs`: refresh the user guide to `main` at `1aca5c2`: full-text patterns,
  fuzzy words, proximity and `NEAR`, `boost`, `ft:locate` with folio and
  line, words joined across `break="no"`, the W3C `contains text` syntax,
  schema-aware XSLT, the HTTP API's `nosniff` and sandbox headers, stopping
  cleanly on `SIGTERM`, the shell's `\language`, `\serialize` and Ctrl+C,
  and the 25 Nov QT3 pass rates and nightly benchmark.
- `urdr-txn`: write locks are kept by a secret-keyed 64-bit hash of the
  record instead of two copies of its key; a hash collision counts as a
  write conflict. Committing the XMark (104 MB) load takes about 0.1 s
  instead of 0.5 s, with about 90 MB less memory (decision
  `hashed-write-locks`, P1-10).
- `urdr-txn`, `urdr-bufmgr`: recovery no longer damages a B+tree page that
  was an undo page freed by garbage collection and allocated again by a
  split since the last checkpoint; each replay now forgets a page where the
  log frees it (P1-10).
- `urdr-txn`, `urdr-bufmgr`: `VTree::put_sorted` and `BTree::put_sorted`
  write a sorted batch one leaf at a time, and undo records a page at a
  time, with the same log records and formats as a loop of `put`. The
  value index writes its entries this way: loading XMark at scale 1 takes
  8.8 s instead of 10.5 s (P1-14b).
- `urdr-storage-page`: a B+tree page split writes both halves by appending
  the entries in key order instead of copying each one out and inserting it
  again; the pages are byte for byte the same, and a split costs about 40%
  fewer instructions (P0-18b).
- `urdr-nodestore`: storing a document builds its records as a handler of
  `Parser::read` over the bytes in memory, with borrowed tags and text,
  instead of from owned events. Labels are built without a temporary
  buffer and a text node's characters take one exact allocation: about
  61 to 105 MB/s on XMark, and storing the whole document goes from
  about 11.1 to 9.5 s.
  `urdr-xml-parse`: `XmlError::new` is public, so a handler can stop
  reading with an error of its own.
- `urdr-xml-parse`: UTF-8 documents in memory are cut into markup and text
  by our own tokenizer in safe Rust (SIMD search through `memchr`, UTF-8
  checked once per document), giving exactly what `quick-xml` gave; reading
  XMark with a handler goes from about 290 to 385 MB/s (decision
  `own-xml-tokenizer`). The XML conformance test runs every case both as a
  stream and from memory.
- `urdr-index`: a document's path-value index entries are built in one
  shared buffer and sorted in place, instead of as two vectors per
  element and attribute: storing the 104 MB XMark document goes from
  about 6.2 to 5.4 s, with the same entries (P1-14b).
- `urdr-xml-parse`: a `Handler` gets borrowed start tags and names
  (`StartTag`, `NameRef`, `AttributeRef`), and the parser keeps open
  element names in one buffer, so reading with `Parser::read` allocates
  nothing per element; about 15% faster on XMark.
- `urdr-catalog`: the index build after a bulk import reads and decodes
  each document once and fills the value index, the full-text indexes and
  the range indexes from that one pass, with one shared memory budget of
  64 MiB (decision `bulk-import`). It starts only when nothing else uses
  the database and, before it turns the indexes on, checks that no document
  was stored, replaced or deleted in the collections it built; if one was,
  it fails as busy and the indexes stay deferred until the next build. The
  1 GB dictionary loads in 152 s instead of 186 s on a 4-core machine (its
  index build takes 81 s instead of 114 s), with the same peak memory.
- `urdr-txn`: `Database::check_idle` tells whether a transaction, a
  snapshot, a rebuild or a backup uses the database, for builds that commit
  before they rebuild a tree.
- `urdr-index`: `RangeIndex::rebuild` builds several range indexes from one
  sort (`RangeRebuild`), `RangeKeys` computes one document's keys on any
  thread, and `ValueIndex::rebuild_later` with `ValueRebuild::push` takes
  entries computed elsewhere (`DocValues`); `RangeWriter::rebuild` is gone.
- `urdr-fulltext`: `FullTextReader` reads one document's words on any
  thread and `FullTextBuild::add_words` takes them.
- `docs`: refresh the user guide to `main` at `3d0b807`: why two transactions may rarely
  conflict on different records now that write locks keep a hash of each record, the
  28 Nov nightly dictionary benchmark (faster lookups; compaction and storing one more file
  slower, cause not known yet), and the 28 Nov QT3 pass rates.
- `clients/studio`: pointing at an element's name in a document tab shows
  the schema's documentation for it (such as the TEI Guidelines'
  description), its attributes and what it may contain; an attribute's card
  shows its documentation too, as the Urðr-XML VS Code extension does.
- `clients/studio`: a project file may name a TEI ODD as its schema;
  Studio compiles it in the browser with the TEI Stylesheets it ships
  (odd2odd, odd2relax, TEI P5 4.12.0), checks the document against the
  result with its Schematron rules, and keeps the compiled schema, as the
  Urðr-XML VS Code extension does.
- `urdr-validate-wasm`: outline a document's schema for suggestions, as the
  server's `DescribeSchema` does (also RELAX NG compact syntax), and check
  XQuery, XPath and XSLT without running them, asking for imported modules
  as validation asks for schemas. Lets Urðr Studio suggest, fix and check
  as you type in project files and the offline app.
- `clients/studio`: project files and the offline app get suggestions,
  quick fixes and hover cards from their schemas, worked out in the
  browser; queries are checked as you type without a server; a
  stylesheet's errors show under Problems as you type, before a run.
- `clients/studio`: Go to id (F12) on a TEI pointer into another document,
  such as `persons.xml#p1`, opens that document at the element with the id,
  as the Urðr-XML VS Code extension does.
- `urdr-engine`: fix a rare `FODC0002 "… was not read before the query ran"` on a
  read-only `ft:search` over a collection or document while others write
  (production audit S0). The plan chooses the full-text index in one job and
  the documents are read in another; when the index stopped answering in
  between (a big document stored in batches defers the collection's indexes
  until its entries are added, or the index was dropped), the read now reads
  the documents whole and the nodes are searched directly. A collection that
  got a sub-collection in between is searched directly too, instead of
  missing the sub-collection's documents.
- Urðr Studio: the project switcher in Query edits the open project (name,
  icon, colour), a project in a folder on disk included. **Add databases**
  in a project's "In the database" section picks the server's databases
  it works with, and Browse's **Add to project** adds a database,
  collection or document to any project, not only the open one
  (ST-13).
- Urðr Studio: `npm run dev` and `npm run design` build the TypeScript
  client in `clients/typescript` first when its build is missing or out of
  date, so a fresh checkout no longer fails with "Failed to resolve import
  "@urdr/client"".
- CI: pull requests run Urðr Studio's browser tests only when Studio, the TypeScript client, the protocol, the user guide or a Studio-facing crate (server, HTTP API, protocol, engine, security, serializer, validator) changes. Deeper engine changes keep the client's live tests and skip about 10 billed minutes; `main` still runs everything (decision `studio-e2e-scope`).
- `clients/studio`: quick fixes for schema problems, from the schema's outline: add a required attribute, change an element or value to one the schema allows, remove or rename an attribute it does not; Check again (F8 with XMLSpy's keys) now checks an unchanged text too (ST-12c part 3).
- `clients/studio`: TEI id links in document tabs: Go to Id (F12), Find Pointers to Id (Shift+F12) and renaming an id with its pointers (F2); Evaluate XPath on the open document, in the browser, its nodes listed with their paths under a new Found tab beside Problems (ST-12c part 2).
- `clients/studio`: Go to Definition (F12), Find References (Shift+F12) and an Outline tab in stylesheet and XQuery tabs: templates, functions, variables, parameters, modes, keys and attribute sets, across the modules a stylesheet includes or imports and a query imports, read from open tabs, the project or the database (ST-12c part 4).
- `clients/studio`: run a project's stylesheet in the browser while not logged in, with the server's own XSLT processor, reading its includes, imports and `doc()` documents from the project; Cancel and Timeout stop the run (ST-16).
- `urdr-server`: the server sends Studio's preview page
  (`/studio/preview.html`) with a policy of its own, letting Studio frame
  it and the stylesheet output it shows load its styles, images and
  fonts from the web, while running none of the output's scripts
  (decision `preview-page`). Studio's other pages keep their policy and
  still cannot be framed.
- `studio`: **Preview** of an HTML output now shows the page as a
  browser would, with its styles, images and fonts from the web, in a
  preview page of its own whose policy runs none of the output's scripts
  (decision `preview-page`). Studio's own policy stays as it is; where
  the host does not let the preview page be framed, the output is shown
  inline as before. While an output is previewed, the stylesheet runs
  again as you edit it, its Source tab or a project file, and the page
  follows. **Preview with its stylesheet**, in an XML tab's right-click
  menu, opens the stylesheet the document's `xml-stylesheet` instruction
  names, with the document as its Source, and previews the result.
- `desktop`: the app serves Studio's preview page on a scheme of its own,
  `urdr-preview`, so the preview shows web styles in the app too.
- `urdr-validate-wasm`: the module gets a 16 MiB call stack instead of the linker's 1 MiB, so stylesheets and XPath run offline in Studio nest functions and templates up to the call limit and stop there with `LIMT0002`; before, about 55 nested function calls overran the stack and crashed the browser tab or failed with "memory access out of bounds".
- `clients/studio`: XPath coloured in XSLT and Schematron expression attributes and attribute value templates; the cursor's element path in the status line, with Copy XPath; Select Element and Go to Matching Tag (Ctrl+Shift+\); Format keeps an element the schema lets hold text as written (ST-12c part 1).
- `urdr-validate-wasm`: runs XSLT stylesheets offline on the engine's own processor, for Urðr Studio, with includes, imports and `fn:doc` read from the caller's files (decision `offline-transform`); the shared host helpers move from `urdr-engine` into `urdr_xslt::host`.
- `clients/studio`: element actions as in Oxygen XML Editor in document and stylesheet tabs: Surround with Tags (a schema-aware list, elements that may hold the selection first), Surround with the Last Tag, Delete Element Tags, Split, Join and Rename; and a Keys setting with Studio, Oxygen and XMLSpy presets (ST-12b, #666).
- `urdr-xml-parse`, `urdr-bench`, `urdr-difftest`, `urdr-qt3-runner`,
  `urdr-compare`: move to quick-xml 0.42, which hands out text as UTF-8
  strings; invalid UTF-8 is still reported as an encoding error.
- `urdr-security`, `urdr-http-api`, `urdr-engine`, `urdr-server`: move to
  getrandom 0.4, base64 0.23 and toml 1.2. criterion stays on 0.7, since
  0.8 builds C code that the cross-compiled clippy jobs cannot build.
- `urdr-wal`: appending a log record costs about a fifth of what it did. The
  body is searched for runs of zeros once, not twice, in 32-byte blocks read
  eight bytes at a time, and is no longer copied before it is encoded. The
  bytes written to the log are unchanged. Storing documents in the 5 MB
  dictionary workload takes 13% fewer instructions (performance review
  of 25 Nov 2026).
- `urdr-bufmgr`: a B+tree page is checked in full once for each version
  of its bytes instead of on every access (decision `page-check-once`,
  item W1 of the performance review of 25 Nov 2026). The buffer manager
  keeps a checked mark per page (`BufferManager::read_checked`,
  `PageWrite::is_checked` and `mark_checked`) that every change to the
  page clears; `Trees::node_checks` counts the full checks. A put or
  delete now runs one check where it ran one per tree level plus three;
  reads of unchanged pages run none. In the 5 MB dictionary workload,
  storing documents takes 14% fewer instructions and the whole run (load,
  lookups, single saves) 10% fewer; wall-clock time at 30 MB stays within
  its run-to-run noise.
- `urdr-storage-page`: `NodeRef::from_checked_bytes` and
  `Node::open_checked_bytes` view a page that already passed the check.
  A read-only node view no longer panics on bytes that would fail it.
- `studio`: Browse's collection and preview panels start with the editor's toolbar: where you are on
  the left, then ⋯, text buttons and one filled main action (Upload, New collection, Edit, Open or
  Download). The other actions, among them New document, Upload folder, Back up, Compact, Download,
  Delete and Drop, are in ⋯, which lists the right-click menu.
- Tests: `urdr-engine` and `urdr-xq-exec` build their integration tests as one test program each (`tests/main.rs`) instead of 63 separate programs, which cuts their build output from about 13 GB to under 1 GB in a local debug build and keeps CI within the runner's disk.
- CI: the Linux test job frees runner disk first and builds third-party crates without debug info, so it no longer runs out of space (linker bus errors, "No space left on device").
- `urdr-nodestore`: a stored document builds each element and attribute name once, so asking a node for its name no longer allocates (performance finding R4).
- `urdr-nodestore`: reading a whole document fetches its chunks in one scan of the chunk tree instead of one lookup per chunk (performance finding R5).
- `urdr-engine`: a document with more scan hits than a partial read takes moves to a whole read as soon as it passes the limit, instead of collecting every hit first (performance finding R7).
- `urdr-bench`: the parse benchmark measures `urdr-xml-parse` next to raw `quick-xml`, so the cost of our parser layer shows (performance finding W4).
- `urdr-xml-parse`: ASCII names and text are checked byte by byte without decoding characters, which makes parsing about 15% faster (performance finding W4).
- `urdr-bench`: `urdr-dictbench` uses mimalloc, the server's memory allocator, so its numbers match the server's (performance finding W5).
- `urdr-engine`: `count`, `exists` and `empty` over a path with one value condition
  (`count(collection("db/dict")//entry[@type = "x"])`, `exists(…//lemma[. = $w])`,
  `count(…//lemma[starts-with(., "pro")])`) are answered from the value index without reading a
  document, when the index decides every hit. `(…)[1]`, `(…)[position() le N]`, `head(…)` and
  `subsequence(…, s, l)` over such a path read only the documents of the first hits. A value
  longer than the index keeps or a wrapper element among the hits reads every hit as before
  (performance review, finding R1, follow-up).
  On the 100 MB dictionary `count(collection("db/dict")//usg[. = "zř."])` (81,044 hits) went
  from 2.1 s to 18 ms and `count(…//lemma[starts-with(., "pro")])` from 124 ms to 13 ms.
- `urdr-xq-plan`: `exact_scan` tells which expressions an index's hits stand for exactly, for
  the engine and the evaluator alike.
- `urdr-engine`: `count`, `exists` and `empty` over a path from a collection or document
  (`count(collection("db/dict")//lemma)`) are answered from the path index, and `count`,
  `exists` and `empty` of a collection itself from the catalog, without reading a document.
  `(…)[1]`, `(…)[position() le N]`, `head(…)` and `subsequence(…, s, l)` over such a path
  read only the first documents with hits. Only these exact shapes count; anything else
  reads every hit as before, with the same answer (performance review, finding R1).
  On the 100 MB dictionary `count(collection("db/dict")//lemma)` went from 2.9 s to 8 ms,
  `(…)[1]` from 2.9 s to 8 ms, and `count(collection("db/dict"))` from 1.9 s to 0.05 ms.
- `urdr-engine`: `count(ft:search(…))` in XPath 1.0 compatibility mode no longer fails
  with `FODC0002`: the count from the full-text index is asked for in that mode too.
- `urdr-xq-plan`: a step predicate that asks for `position()` or `last()`, such as
  `collection("db/dict")//entry[position() le 2]` or `//sense[last() = 1]`, counts among
  each parent's children again. As a filter over an index scan it counted among every
  node the index lists, so such queries gave too few nodes.
- `urdr-index`: `PathIndex::count_each` counts a path's nodes per document from the index
  entries, without decoding their labels.
- `urdr-xq-exec`: hosts can count for the evaluator: `IndexResults::scan_count` and
  `AvailableDocuments::collection_count`.
- `urdr-xq-exec`: a variable passed to a declared function whose parameter type keeps values as they are (`element()*`, `item()*`, no type) is no longer copied on each call. The function sees the caller's sequence, so a lookup such as `$tracks[artist = $a]` over the parameter gets a lookup table too.
- `urdr-xq-exec`: a filter such as `$tracks[artist = $a]` that runs again over the same sequence is answered from a hash table of its keys, built once, instead of testing every item each time. Joins of two lists no longer grow with their product: QT3's `itunes` demo now runs in about 3 seconds instead of 100. Results and errors stay exactly those of testing each item.
- `urdr-catalog`: a bulk import now defers a collection's full-text and range
  indexes along with its value index, and builds them once at the end, the
  full-text index straight into packed records and each range index sorted
  and written in place; searches and lookups read the text meanwhile, with
  the same answers (decision `bulk-import`). The 1 GB dictionary loads in
  216 s instead of 1,651 s on a 4-core machine, with a peak of 1.4 GB.
- `urdr-index`: `RangeIndex::build` builds a range index over many documents,
  computing keys on helper threads when the evaluator allows it
  (`KeyEvaluator::for_threads`) and writing the sorted entries in place
  (`RangeWriter::rebuild`); declaring a range index on a full collection
  uses it.
- `urdr-bench`: `urdr-dictbench` reports where the load time goes and the
  peak memory of each step, and gives the compaction copy the server's cache.
- `urdr-compare`: the XSLT comparison with Saxon also measures the same transformation run again in one process, as a server runs it (`compare.py --again N`). `urdr-xslt-run --repeat N` keeps the compiled stylesheet between its runs, as the server does, through the new `xslt::run_kept` (X-02).
- `urdr-xslt`: an `xsl:key` whose patterns name the attributes they match (`match="@rendition[...]"`, `match="a/@n | b"`) builds its table from those attributes, as a key on named elements does from those elements, instead of reading every node and attribute of the document. For a key on one attribute of a 20 MB document the table takes 0.28 s instead of 0.83 s (X-02).
- `urdr-xslt`: reading a source document under `xsl:strip-space` or `xsl:preserve-space` decides once for each element name whether its whitespace text is stripped, instead of testing every rule for every element. TEI to HTML runs 1.4% fewer instructions (X-02).
- `urdr-xq-functions`: new function `urdr:attributes-first($content)`, XSLT's rules for the attributes in the content of an element (a later attribute replaces an earlier one of its name, an attribute after other content is `XTDE0410`). `urdr-xslt` calls it once for each element it makes instead of running loops over the content in generated XQuery (X-02).
- `urdr-xslt`: the name of an `xsl:attribute` or `xsl:element` written without a value template is resolved when the stylesheet is compiled, not each time the instruction runs. A wrong name is still reported when the instruction runs (X-02).
- `urdr-xq-exec`: an element constructor whose content is a call of `urdr:attributes-first`, as XSLT writes for the elements it makes, builds that content straight into the element and applies XSLT's rules for attributes itself (a later attribute replaces an earlier one of its name, an attribute after other content is `XTDE0410`), instead of computing the whole content, handing it to the function and copying the result in. The element is the same. When the content has two errors, the one whose item comes first is now reported (X-02).
- `urdr-xslt`: `xsl:call-template` passes the caller's current mode and template rule only to named templates that use them, directly or through templates they call, and a call without tunnel parameters of its own passes the tunnel map unchanged. A call to such a template takes less than half the time it did (X-02).
- `urdr-xml-parse`: an in-memory tree keeps the values of its text nodes, attributes, comments and processing instructions in blocks of 64 KiB instead of one allocation each, and a node takes 48 bytes instead of 64. The tree of a 20 MB document with 1.7 million nodes takes 128 MB instead of 180 and is built with 6% fewer instructions; what a tree answers is unchanged (X-02).
- `urdr-xml-parse`: a builder for a constructed node (`TreeBuilder::fragment`) owns no memory until it is given a node, and a tree no longer makes its own strings for the `xml` prefix: constructing a small element takes six allocations fewer (X-02).
- `urdr-compare`: the XSLT comparison page has the measurement on `main` with the evaluator's prepared
  function bodies (#755), and transformations of stored documents against BaseX with Saxon (X-02).
- `urdr-compare`: the XSLT comparison page has the measurement on `main` with paths and predicates
  run from prepared steps (#762): ahead of cold Saxon on all ten workloads, 1.3 to 3.2 times warm
  Saxon's time (X-02).
- `urdr-compare`: the XSLT comparison measured again on `main` with the source read on several
  threads (#823): when both run the same transformation again, Urðr is ahead of Saxon-HE on six of
  the ten workloads and of BaseX with Saxon on all seven measured inside the database. The parser's
  page sets the reader beside `quick-xml` (X-02).
- `urdr-compare`: the XSLT comparison page has the tables of 28 November 2026, measured again against Saxon-HE and BaseX on `main` with the faster writer, the UTF-8 check and the grouping keys (work package X-02).
- `urdr-compare`: `docs/testing/xslt-comparison.md` has the ten workloads on one, two and four threads
  against Saxon, measured on `main` with #792 (X-02).
- `urdr-compare`: the tables of `docs/testing/xslt-comparison.md` (first run, the same transformation
  again, inside the database) are measured again on `main` with the default of four threads (#796),
  against Saxon-HE and BaseX with Saxon in the same run (X-02).
- `urdr-xslt`: an element or attribute name worked out at run time (`<xsl:element name="{$n}">`) that has no prefix is checked and made in one step, instead of being taken apart and looked up in the namespaces in scope (X-02).
- `urdr-xq-functions`: new function `urdr:in-scope-namespaces($element)`, the namespace nodes of an element's in-scope namespaces in the order the element declares them. `urdr-xslt` uses it for `xsl:copy` of an element, one call instead of two function calls and a constructor for each prefix; the copy declares its namespaces in the same order as before (X-02).
- `urdr-xslt`: a mode with eight or more template rules that each match elements of one name picks the rules to test from the element's name, through a map built once per run, instead of testing every rule in turn (X-02).
- `urdr-xq-exec`: whether a predicate or path step reads `last()` is found once per run, not each time it is given a focus.
- `urdr-xq-exec`: `preceding` and `preceding-sibling` step back one node at a time on parsed and constructed trees (`TreeSource::previous_in_order`), instead of reading the document up to the node on every step; `preceding::pb[1]` over a 20 MB TEI corpus no longer takes time in the square of its size.
- `urdr-xq-functions`: `fn:distinct-values` compared each value with every distinct value kept so
  far, so 40,000 distinct strings took 9 s. With the codepoint collation it now looks values up in a
  table by map key, as `urdr:group-by` does, and takes time in proportion to their number. The
  result is the same, for `NaN`, numbers of different types and dates with and without a timezone
  too (X-02).
- `urdr-xml-parse`: a large document held in memory can be read on several threads
  (`divide::parse_tree_on`, and `divide::read_tree` for a caller with a handler of its own). The
  document is cut at tags into parts, each part is read into a table of nodes on a thread of its own,
  and the tables are joined into the tree the single reader builds, node for node. The caller says
  how many threads it may use. A document under half a megabyte, one that is not UTF-8, one with a
  document type declaration and one with any error is read by the single reader as before, with the
  same error. Reading a 20 MB dictionary takes 42 to 45 ms on four threads instead of 103 to 109 ms,
  and the process peaks at 171 MB instead of 107 MB while it does (X-02).
- `urdr-xslt`: `parse_source_on` reads the source of a transformation that way, stripping whitespace
  as `parse_source` does (X-02).
- `urdr-compare`: `urdr-xslt-run` reads the source document on the threads of its `--cores` (X-02).
- `urdr-xslt`: on several threads a turn of a divided loop is given a document read before without
  waiting for the turns before it, also through the document sets the processor puts around a host's
  documents (the note of what was read, the copies without type annotations, the copies built with the
  whitespace rules). `urdr-compare`: the runner's files say which documents they have at hand and find
  a file once for each URI; `odd2odd` takes 0.39 s instead of 0.44 s or more on four threads (X-02).
- `urdr-engine`, `urdr-server`: the documents the last requests read whole are kept as trees
  between requests, up to 256 MiB for all databases together (`--document-cache`,
  `[storage] document_cache`, `OpenOptions::document_cache_bytes`; 0 keeps none). A query or
  a transformation of the same content, known by its database and content ID, no longer
  fetches and decodes it again. Permissions are checked on every request as before, and
  nothing read in an open transaction is kept (decision `document-cache`, X-02).
- `urdr-nodestore`: `StoredDocument::again` gives a read document as another tree, with an
  identity of its own, without reading or copying it: what was read is shared between the
  two (X-02).
- `urdr-xq-exec`: a document constructor that the content of another constructor reaches through a sequence, a conditional, a FLWOR expression, a simple map or a pragma builds its content as children of the open node, instead of making a document node whose children are then copied in. The nodes and the errors are the same (X-02).
- `urdr-xq-exec`: an element constructor written directly in a document constructor has the namespaces that enclosing direct element constructors declare (XQuery 3.1, section 3.9.4). It had only its own: `<o xmlns:z="urn:z">{ document { <e/> } }</o>` built an `e` without `z` before it was copied (X-02).
- `urdr-xq-syntax`: the parser keeps the tokens it read last instead of reading a token again each
  time it looks ahead; parsing the expressions of the TEI to HTML stylesheets takes 38% fewer
  instructions, with the same trees and the same error places (X-02).
- `urdr-xslt`: a piece of generated query text is parsed once for a stylesheet, not once for each
  instruction that uses it (X-02).
- `urdr-xq-functions`, `urdr-xslt`: `xsl:number` writes its numbers with one built-in function, `urdr:format-numbers`, instead of generated XQuery; a format with no token (`format="-"`) is written before and after the numbers (X-02).
- `urdr-xslt`: `xsl:for-each-group` with a key that is plainly one atomic value for every item (a call of
  `string`, `lower-case`, `count` and the like, `||`, a comparison with `=`) no longer makes an array
  for each item: the grouping workload of the Saxon comparison takes 0.56 s instead of 0.74 s (X-02).
- `urdr-xq-functions`: `urdr:group-by` and `urdr:group-adjacent` take one atomic value in place of an
  array for an item with that key alone, and a function that takes a double no longer writes out the
  digits of an integer argument to convert it (`substring($s, 1, 1)`) (X-02).
- `urdr-xslt`: `xsl:for-each-group` with `group-by` (without `composite`) or `group-adjacent` and the codepoint collation finds its groups with one built-in function, `urdr:group-by` or `urdr:group-adjacent`, instead of generated XQuery that made a map entry for every key of every item and read each member of a group by its position. Groups without `xsl:sort` are no longer sorted. The keys are computed with the population as the focus, without a loop and an array of atomized values for each item. The grouping workload of the Saxon comparison runs 13.5 thousand million instructions instead of 24.5; its transformation takes about 1.8 s instead of 4.2 s (X-02).
- `urdr-xq-functions`: new functions `urdr:group-by($items, $keys)` and `urdr:group-adjacent($items, $keys)` give the groups of a sequence, from one array of grouping keys for each item, as one array of the key and the items for each group (X-02).
- `urdr-xml-parse`: `Parser::read` hands a document to a `Handler` piece by piece, without an
  owned event for every text and tag; `TreeBuilder` is one, and `parse_tree` and
  `parse_document` read with it. With the names met last kept at hand, reading a 20 MB
  document into a tree takes a quarter fewer instructions (X-02).
- `urdr-xml-parse`: a tree's table of nodes makes room once for the rest of its document
  (`TreeBuilder::progress`) or for a known number of nodes (`TreeBuilder::reserve`) instead
  of doubling: the tree of a 20 MB document takes 180 MB instead of 276 (X-02).
- `urdr-xslt`: source documents are read with a handler. Whitespace before, in and after an
  entity reference is one text, and is stripped only when all of it is whitespace: `x&s;`
  with an entity of one space lost that space in an element named by `xsl:strip-space`
  (X-02).
- `urdr-xq-exec`: an element or document constructor builds the nodes its content constructs inside a sequence, an `if`, a FLWOR expression, a simple map or a pragma straight into itself, instead of building each as a tree of its own and copying it in. The nodes, their namespaces and the errors are those of the copy. `<r>{ for $i in 1 to N return <a b="{$i}"><c>{$i}</c></a> }</r>` runs 8,315 instructions for each `a` instead of 18,829; `urdr-evalbench` has it as the case `construct-into` (X-02).
- `urdr-xslt`: `key()` asked for a string, an untyped value or a URI takes the nodes its index holds for that value without testing each of them again against the key's pattern and `use` expression. The TEI `odd2odd` stylesheet runs a fifth faster; what `key()` returns is unchanged (X-02).
- `urdr-xml-parse`: a parsed tree gives a visitor the in-scope namespaces of an element without
  building the list (`TreeSource::each_in_scope_namespace`), which `xsl:copy` asks for with every
  element it copies: `odd2odd` runs 3.98 thousand million instructions instead of 4.05 (X-02).
- `urdr-xslt`: an `xsl:number` whose format, language, ordinal and grouping settings are constant parses its format once, in a global variable, instead of on every call (X-02).
- `urdr-xslt`: `xsl:number` with `level="single"` or `"multiple"` and no `from` finds the nodes it counts from the node numbered upwards, and `"multiple"` with a `count` pattern keeps the numbers of each ancestor, instead of testing every ancestor for each number (X-02).
- `urdr-xslt`: `xsl:number` with the default `count` works out places only for the element names that are numbered, instead of for every node of the tree or of the parent (X-02).
- `urdr-xml-parse`: `Parser::from_bytes` parses a document held in memory. UTF-8 is read where it lies, without a buffered reader and without a copy of every tag and text on the way; other encodings and XML 1.1 documents go the way of `Parser::new`, and the events, positions and errors are the same on both. `parse_tree`, `parse_document`, `parse_to_events` and `fn:parse-xml` use it (X-02).
- `urdr-xml-parse`: less work for every event. Text of an XML 1.0 document is checked for forbidden characters by its bytes, attribute values are normalized in runs, an open element keeps no copy of its tag name, a name without a prefix is validated once, the bytes read are kept aside only until the root element starts, and the tree builder finds a name it has seen without copying its parts and reuses its text buffer. Reading the 20 MB dictionary of the Saxon comparison into events takes 2.2 thousand million instructions instead of 3.4, and building the tree from them 0.76 instead of 0.96 (X-02).
- `urdr-xslt`: source documents and stylesheet modules are read with `Parser::from_bytes`; whitespace text is tested for stripping without a second copy, and text in an element where nothing is stripped goes straight into the tree. With the parser's changes the `identity` workload of the Saxon comparison runs 6.5 thousand million instructions instead of 8.3, of which reading the source is 3.4 instead of 5.1 (X-02).
- `urdr-xml-parse`: text that needs no checking beyond its bytes (no control character, no `]]>`, no line end to normalize) is found in one pass, a tag that is only a name is not split character by character, and names are checked against a byte table. Asking a tree for an element's namespaces in scope makes no strings for the `xml` prefix. Reading a 20 MB document takes about a tenth fewer instructions; nothing it reads or rejects changes (X-02).
- `urdr-xslt`: a stylesheet with no `xsl:strip-space` does not look up each element's name while its source is read (X-02).
- `urdr-xq-exec`: a global variable's value is shared instead of copied on each reference, and `count($g)`, `$g[$i]`, `subsequence($g, ...)`, `$s[last()]` and `$s[last() - $i]` go straight to the length or position of a bound sequence, local or global (X-02).
- `urdr-xslt`: `xsl:number level="single"` and `"multiple"` find a node's place among its counted siblings in an index built once per parent, and `level="any"` looks the node up by `generate-id` instead of a binary search through user functions (X-02).
- `urdr-xslt`: an `xsl:key` whose patterns each name the elements they match builds its index from those elements only, not from every node and attribute of the tree (X-02).
- `urdr-compare`: `xslt/compare.py` masks `generate-id()` values, the processor's name and the space in `<br />` when comparing outputs, and the findings in `docs/testing/xslt-comparison.md` are updated (X-02).
- `urdr-xq-exec`: `fn:id` and `fn:element-with-id` on a tree built under `construction preserve`, such as an XSLT temporary tree, look IDs up in a table the tree builds once, instead of reading every element on each call (X-02).
- `urdr-xslt`: in a stylesheet with `xsl:result-document`, an element whose content cannot hold a result document is built without the wrapper that lets result documents rise out of it, and other elements test their content once for nodes only instead of filtering it twice (X-02).
- `urdr-xq-exec`: `evaluate_to_document` runs a plan and builds its result into a document node, the one `document { $value }` makes of the result, without building the result's nodes first and copying them (X-02).
- `urdr-xslt`: the principal result tree is built that way where the whole result is that tree: no `xsl:result-document` in the stylesheet, no raw results asked for, no `item-separator`. The tree is the same; a transformation that mostly makes elements runs about a tenth to a quarter faster (X-02).
- `urdr-xq-plan`, `urdr-xq-exec`: `LowerOptions::rising_maps` names a map key for an XSLT host. A map with that key among the items of an element constructor's content is left out of the content and follows the element in the constructor's result, so it rises to the top of the result through any number of elements. Without the option nothing changes (X-02).
- `urdr-xslt`: the markers of `xsl:result-document` rise that way. A stylesheet with an `xsl:result-document` no longer has the content of every element computed first, tested for markers and copied in: its elements are built in place like those of any other stylesheet. The TEI stylesheets' HTML transformation runs about 15 to 20% faster (X-02).
- `urdr-xdm`, `urdr-xml-parse`, `urdr-xq-exec`: the `descendant` and `descendant-or-self` axes
  of a parsed or constructed tree no longer go from node to node. The tree keeps its nodes in
  document order and finds the next node of a kind or a name below a node itself
  (`TreeSource::next_below`, `TreeSource::scans`), reading a limited number of nodes for one
  question so that a query can still be cancelled. An element reached on `//*` costs 383
  instructions instead of 780 (X-02).
- `urdr-xslt`: the index of an `xsl:key` whose patterns name up to eight element names is built
  from one descendant step for each name instead of a test of every element (X-02).
- `urdr-xml-serialize`: writing a result takes a third of the time for XML and half for HTML (the 20 MB
  dictionary 77 ms instead of 260 ms). An element no longer compares its empty prefix and namespace
  with its parent's byte by byte (on processors with AVX-512, glibc's `memcmp` takes about 100 ns for
  two empty strings), lists its children or copies its name in lower case, and text is searched for
  characters to escape through a table. The output is the same (X-02).
- `urdr-xml-serialize`: the `xml`, `xhtml` and `html` methods write a large result in about a third of the instructions, with the same output. Text and attribute values are written in runs of characters that need no escape, instead of character by character from a copy of each value; an element that declares no namespaces and is written with its parent's prefix and namespace no longer asks the tree for its in-scope namespaces; and names, attribute values and what indentation and HTML need to know about an element are no longer copied or worked out for every element. Writing the 20 MB result of the identity workload of the Saxon comparison takes 1.3 thousand million instructions instead of 3.5 (X-02).
- `urdr-xdm`: `TreeSource::string_value_ref` lends the string value of a node where the tree keeps it as one string, and `TreeSource::declares_namespaces` says whether an element's in-scope namespaces may differ from its parent's; both have defaults that are always right. `NodeHandle::string_value_cow` and `NodeHandle::declares_namespaces` ask for them (X-02).
- `urdr-xml-parse`: the in-memory `Tree` lends the values of its text, attribute, comment and processing-instruction nodes and knows which elements declare no namespaces (X-02).
- `urdr-xslt`: the built-in rule of `on-no-match="shallow-copy"` copies an element whole when no template rule of the mode can match a node inside it (the mode has no rules, or its rules name up to four elements and none of them is inside), instead of applying templates to every node of it. The identity workload of the Saxon comparison runs 10.5 thousand million instructions instead of 26.0; its transformation takes about 0.6 s instead of 3.7 s (X-02).
- `urdr-xq-functions`, `urdr-xslt`: `xsl:value-of`, `xsl:attribute`, comments and processing instructions make their string with one built-in function, `urdr:simple-content`, instead of generated XQuery, and content of text only is joined without its text nodes being made (X-02).
- `urdr-nodestore`: a stored document finds the next node of a kind or a name below a node by
  reading its list of nodes (`TreeSource::next_below`, `scans` true), as a parsed tree does, so
  the `descendant` axes of a query or a stylesheet no longer go through it from node to node.
  Nothing stored changes (X-02).
- `urdr-xq-functions`: `normalize-space`, `lower-case`, `upper-case`, `substring` and `string-join` give
  their argument back when there is nothing to change, and build their result in one pass otherwise. A
  grouping key of four such calls takes 0.97 µs instead of 1.16 µs; the `group` and `sort` workloads of
  the XSLT comparison take 0.50 s and 0.83 s instead of 0.53 s and 0.85 s (X-02).
- `urdr-xslt`: in a mode whose rules are picked by element name, a text node tries only the rules whose patterns can match a text node and then the built-in rule, instead of every rule that names no element; the table of names is keyed by the name itself (X-02).
- `urdr-xml-parse`: a node of a parsed or constructed tree takes 32 bytes instead of 48. A tree has each
  of its names once and a node holds the place of its name; an element's links and another node's value
  share three numbers. Reading a 20 MB document takes 107 ms instead of 116 ms and 30 MB less memory;
  the `identity` workload of the XSLT comparison takes 0.28 s instead of 0.31 s (X-02).
- `urdr-xslt`: a template called in temporary output state passes its tunnel map on as it is
  instead of building it again for every call it makes, and the line of an error in a
  stylesheet is found from the lines of its module, which are found once, instead of by
  counting line ends from the start of the module for every error raised (X-02).
- `urdr-compare`: the XSLT comparison with Saxon measured again, after the faster serializer
  and parser: ahead of cold Saxon on nine of the ten workloads (X-02).
- `urdr-xq-plan`, `urdr-xq-exec`: a `typeswitch` that begins with four or more cases for single
  elements by name (`case element(tei:p) return ...`) finds the case of an element in a table
  of those names instead of trying the cases in order, and the result of a case is built in
  place into the node under construction (X-02).
- `urdr-xslt`: a mode with many rules naming elements chooses among them with such a
  `typeswitch` and a direct call instead of a map of function items: the `templates` workload
  runs 15% faster (X-02).
- `urdr-xml-parse`: reading a document held in memory checks that it is UTF-8 with `simdutf8`, several
  bytes at a step, which takes about a tenth off reading a large document (the 20 MB dictionary 115 ms
  instead of 127 ms). Input that is not UTF-8 gets the same error at the same place (X-02).
- `urdr-compare`: `urdr-xslt-run` allocates with mimalloc on Linux, as the server does, so the Saxon comparison measures a transformation as the server runs it. `docs/testing/xslt-comparison.md` has the comparison measured again: Urðr is ahead of cold Saxon on six of ten workloads, level on one and behind on three (X-02).
- `urdr-compare`: `urdr-xslt-run --cores N` and `compare.py --cores N` run a transformation on N threads
  (decision `query-cores`), each JSON line names the number, and a test checks that 1, 2 and 4
  threads give the same result (X-02).
- `urdr-compare`: `urdr-xslt-run` and `xslt/compare.py` time stylesheets against Saxon-HE on TEI and 20 MB workloads and check the outputs match (`docs/testing/xslt-comparison.md`).
- `urdr-xq-functions`: `fn:id` and `fn:element-with-id` look IDs up in a table each parsed tree builds once (`TreeSource::id_index`); `map:merge` with `combine` no longer copies each key's values on every addition.
- `urdr-xq-exec`: `$s[$i - 1]`, `$s[$t[$j]]`, `subsequence($s, ...)` and `count($s)` go straight to the positions of a bound sequence, which made `xsl:for-each-group group-adjacent` quadratic.
- `urdr-xslt`: `xsl:number level="any"` without `from` lists the nodes it counts once per tree and searches them; a pattern step that is a union filtered by non-positional predicates, `(a|b)[p]//c`, is tested per alternative instead of by searching the whole document (X-02).
- `urdr-studio`: the title bar no longer shows the server address or the open project. The address moves to the status line, with the server's saved name on hover; the project is switched from the Query explorer's head or the Projects page.


## 0.4.0

- `urdr-http-api`: every answer carries `X-Content-Type-Options: nosniff` and `Content-Security-Policy: sandbox`, so stored XHTML or a stylesheet result opened in a browser cannot run scripts on the Studio origin (security sweep 2026-11-24, M7).
- `@urdr/client`: the README links to the user guide by full address, so the links work on npmjs.com too.
- `studio`: `Dockerfile.studio` puts a Studio built from the checkout on an
  existing server image, any published tag (`URDR_TAG`, `latest` by
  default) or another image (`URDR_BASE`), so trying Studio in Docker
  needs no Rust; a rebuild after a Studio change takes seconds (decision
  `studio-docker-layer`). The new "Studio image" workflow checks it on
  pull requests and, run by hand, builds onto a chosen tag and keeps the
  image as an artifact. The main `Dockerfile` installs npm packages in a
  cached layer of their own.
- `studio`: design mode. `npm run design` opens Studio logged in to a
  stand-in server with sample data, so its look can be worked on without
  Rust, a running server or Docker (decision `studio-design-mode`).
  `?as=reader` and the other sample users show what users with fewer
  rights see.
- `urdr-client`: when the server's name has several addresses, each
  connection attempt gets only its share of the connect timeout, so an
  address that does not answer no longer uses it all up. On Windows,
  connecting to `localhost` when the server listens on IPv4 only failed
  with "no answer" after the timeout.
- `urdr-engine`: schema downloads keep to their time limit on Windows. The
  read and write timeouts are now also set on the connection itself, not
  only on a cloned handle, which Windows does not share them with.
- Release workflow: a one-click release no longer fails when pull requests
  are merged into `main` while it runs. `main` is fast-forwarded to the
  release commit when it has not moved, and the release commit is merged
  into it otherwise; the tag stays on the tested commit.
- `studio`: the Logs metrics end-to-end test accepts a pre-release server version such as 0.3.2-rc.1.
- `studio`: check boxes are drawn by Studio (a rounded square, solid
  phthalo with a white tick when checked) instead of the browser's, in
  dialogs, the transform options, index settings and the editor's find
  bar; the grant dialog's database field suggests databases with Studio's
  own list instead of the browser's.
- `studio`: focus no longer glows. A focused field (text field, text area,
  drop-down, search or filter box) shows it by its own border turning
  green; anything else focused gets a 1 px green ring.
- `studio`: the login screen's server colours share the form's full width
  as 36 px tiles again; a later style for Settings had shrunk them to 18 px.
- `studio`: the Projects page lists projects as one-line rows (mark, name,
  then what is in them), with room above the list and the buttons kept
  apart on the right.
- `studio`: editor tabs that do not fit scroll sideways and keep the open
  tab in view.
- `studio`: every dialog shares one layout: a lead line, a close button,
  36 px buttons, and a field's problem shown under that field. The project
  dialog's icon and colour tiles, drawn at 18 px by a clashing style, are
  36 px again.
- `urdr-engine`: `count`, `exists` and `empty` of an `ft:search` that a
  full-text index answers over all its units take the number of hits from
  the index without reading any document (68,000 hits at 1 GB: 3.3 s to
  0.35 s).
- `urdr-fulltext`: keep each two common words next to each other (such as
  "a a" or "k tomu") as one more term, so phrases of common words read one
  short list: at the 1 GB dictionary the first 20 hits of "a a" take 23 ms
  instead of 70. Full-text indexes are rebuilt once on upgrade (decision
  `fulltext-common-pairs`).
- `urdr-bufmgr`: read ahead the B+tree pages a batch of keys leads to, 16
  reads at a time (`BufferManager::prefetch`, `BTree::prefetch`). The
  value, range and full-text indexes use it before writing a document's
  entries, so storing one document into a large database no longer waits
  for thousands of index pages one read after another.
- `urdr-bench`: the dictionary benchmark defers the value index during the
  load as `urdr import` does, and times storing 8 more files one at a time
  into the loaded database ("store one more file").
- `urdr-server`: list `XQFT30` in `Welcome.languages`, reporting XQuery and
  XPath Full Text 3.0 in the handshake (FT-06, invariant 12).
- `urdr-fulltext`: fuzzy and wildcard words walk the index's words about twice as fast, reading a few records per seek instead of 32 (FT-04).
- `urdr-fulltext-core`: `NEAR` and `"…"~N` keep each part's matches in flat vectors rather than a map entry per unit, so proximity of two common words costs about what a phrase does (FT-04).
- CI: Dependabot groups all major updates per folder into one pull request,
  moves the RustCrypto crates together, and leaves `@types/node` and
  TypeScript majors alone (decision `dependency-updates`).
- CI: Dependabot opens grouped dependency update pull requests once a
  month for the Rust workspace, the TypeScript client, Studio, the desktop
  app and GitHub Actions; they skip only the changelog fragment check
  (decision `dependency-updates`).
- CI: Rust is pinned to 1.100.0 in `rust-toolchain.toml` and in every
  workflow, moved with `scripts/rust-toolchain.py bump` (decision
  `rust-toolchain-pin`). The minimum supported Rust rises from 1.88 to
  1.95, which the code already needed, and the MSRV job now really builds
  with it.
- `urdr-security`, `urdr-http-api`, `urdr-xslt`, `urdr-compare`,
  `urdr-qt3-runner` and the desktop app: move to sha2 0.11, hmac 0.13 and
  pbkdf2 0.13 together; SCRAM logins work as before.
- `urdr-engine`: the schema cache docs now say that schema-defined types are freed when their schema is dropped (security finding L7).


## 0.3.2-rc.1

- `urdr-engine`: XML Schemas whose documents import or include each other, as TEI's `tei_all.xsd` and `tei_all_teix.xsd` do, no longer recurse until the server runs out of stack or memory when validating or importing them; each schema document is read once per check (SA-08).
- `urdr-xml-validate`: an XML Schema is read from at most 1,024 schema documents, with includes and imports nested at most 64 deep, so a long chain of documents each naming the next fails with an error instead of overflowing the stack (SA-08).
- `urdr-engine`: checking a document keeps compiled XML Schemas and RELAX NG grammars server-wide, like `import schema` in queries, so `tei_all.rng` and other large schemas are compiled once, not on every check; kept schemas are checked against their stored documents' versions without reading them, so an edit takes effect at the next check (SA-08, decision `query-schema-import`).
- `urdr-engine`: queries run on the server can `import schema` an XML Schema stored in a database or kept from a listed schema site, named by its `at` location (relative to the context document), and use `validate { }` and the schema's types; the schema is read with the caller's permissions, and compiled schemas are kept server-wide by content, so a schema compiles once and an edit takes effect at once (SA-08).
- `urdr-xq-analyze`: `SchemaImportError::NotFound` lets a host say why no schema was found; it is reported as `XQST0059` with the reason (SA-08).
- `urdr-server`: manage range indexes and a collection's value index from every tool (decision `index-admin`). Protocol 1.10 adds `CreateRangeIndex`, `DropRangeIndex` and `SetCollectionSettings`, and `ListIndexes` lists range indexes; all need `manage` on the collection. The Rust client gains `create_range_index`, `drop_range_index` and `set_value_index`, the TypeScript client `createRangeIndex`, `dropRangeIndex` and `setValueIndex`, and the shell `\create-range-index`, `\drop-range-index`, `\value-index`, `\create-fulltext-index` and `\drop-fulltext-index`.
- `urdr-catalog`: `Catalog::set_value_index` turns a collection's value index off or on after it was created; the next value index build drops or adds its entries. `urdr-engine` adds `Session::set_value_index`, and `Session::indexes` lists range indexes (`RangeIndexInfo`).
- Studio: the index screen lists, declares and drops range indexes and turns a collection's value index off and on.
- `urdr-studio`: a double-click on a file in Browse opens it in the editor whenever Studio can edit it: XML documents, schemas and stylesheets as Edit as XML does (read only without write permission), and stored XQuery and XPath files in a query tab. Files too large to edit stay in the preview. Before, a double-click on an XML document opened a query over it.
- `urdr-client`: `Client::query_stream` and `Transaction::query_stream` hand out a query's items as they arrive, and `QueryStream::cancel` stops the query on the server; a stream dropped early is cancelled with the next request.
- `urdr-shell`: query results print item by item as they arrive, and Ctrl+C while a query runs cancels it and keeps the shell open.
- Studio: stylesheet tabs list `xsl:message` output and failed `xsl:assert` texts under Messages, also when a run stops, and Parameters has a Check xsl:assert switch, kept with the tab.
- Studio: query tabs have a Variables picker that binds the query's external variables, one `name [as TYPE] = value` per line, kept with the tab.
- `urdr-shell`: `\transform` and `\transform-save` take `--source DB PATH`, `--source-file FILE`, `--stylesheet-file FILE`, `--template NAME`, `--mode NAME` and `--bound`, so the shell can run sent stylesheets and sources, sources in other databases, initial templates and modes, and typed parameters.
- `urdr-client`: `Query::language`, `Query::language_version` and `Query::parameter` run XPath, ask for a language version and set serialization parameters such as `indent`.
- `urdr-shell`: `\language xquery|xpath [VERSION]` and `\serialize NAME VALUE|off` set the query language and serialization parameters for every query.
- `urdr-engine`: a stylesheet sent as text with no database or path can
  read stored documents with `doc('/database/path')` (its base URI is now
  `urdr:/`) instead of failing with `err:FODC0005` (X-03).
- `urdr-xml-serialize`: a stored document written in another encoding,
  such as ISO-8859-1, comes back with `encoding="UTF-8"` in its XML
  declaration, matching the UTF-8 bytes, so re-parsing it keeps accented
  letters. Stylesheet modules stored that way now run correctly too.
- `urdr-studio`: a reload that logs in again with the tab's kept token
  reopens the place its address names, and the Back and Forward test
  expects no login form after a reload.
- `urdr-studio`: a new Home (decision `studio-home`). It works without a server too: "Continue where you left off" with the last query and the open project, recent queries with how each run went, and a Learn card; the offline app now opens on Home, with the projects and the saved servers. Logged in, a Server band and the databases as tiles; administrators also see the server's uptime, connections, requests, failures and disk, each database's size and last backup, and the server's latest requests, read on open and with Refresh.
- `urdr-bufmgr`: writing back pages no longer copies a page that was evicted
  or freed while the write waited for another page. Its memory had already
  been handed back, which on Windows crashed the process with an access
  violation; elsewhere the stale copy was read and then left out.
- `urdr-engine`: when a schema site's name has several addresses, each
  connection attempt gets only its share of the download's time limit, so
  an address that does not answer no longer uses it all up. On Windows,
  `localhost` schemas served over IPv4 only were reported as too slow.
- `xtask`: `cargo xtask set-version <VERSION | patch | minor | major>` sets the
  release version in `Cargo.toml`, `Cargo.lock`, both `package.json` and
  `package-lock.json` files and the TypeScript client's `CLIENT_VERSION`. The
  Release workflow gains a `bump` choice (and takes a new `version`) that sets
  the version and folds the changelog before testing, then moves `main` to that
  commit when it publishes, so a release can be started at any time in one run.
- `scripts`: the test-suite fetch scripts that download only some files
  (RELAX NG, Schematron, XSLT 3.0, XQUTS, XQFTTS) fetch those files' contents
  before checking them out, and pass sparse-checkout patterns on standard
  input, so the Windows runners fetch them instead of failing or checking out
  nothing.
- `urdr-engine`: making a backup, and restoring or copying one, works on
  Windows: their files are flushed through a handle opened for writing, as
  Windows requires, instead of failing with "Access is denied".
- `urdr-qt3-runner`: test files get valid `file:` URIs on Windows
  (`file:///D:/...` instead of `file://D:\...`), so queries that resolve
  against their base URI, such as the XQFTTS stop-word cases, work there.
- `urdr-engine`: test that a database written by the 0.3.1 release, with a
  range index, a full-text index, a binary resource and replaced and deleted
  documents, opens with all of it, and that `urdr upgrade --check` and
  `urdr upgrade` handle its data directory (PR-01).
- `docs`: add "Running a server in production" to the user guide: recommended limits with a memory budget and small, medium and large profiles, a comparison with BaseX's defaults, and how to get a trusted TLS certificate from Let's Encrypt or a university's IT.
- `docs`: refresh the user guide to `main` at `58b5dd7`: `?output=raw` for whole pages over HTTP, the `urdr:default-collation` pragma, collections bound to variables still using the indexes, the XML Schema file limits (1,024 files, 64 deep), and the 24 Nov QT3 pass rates and nightly benchmark.
- `@urdr/client`: export `BUILTIN_FUNCTIONS`, the server's built-in functions for an editor's completion, generated from the server's function table and checked by the `urdr-xq-functions` test `function_catalog` (formerly `studio_catalog`, which wrote Studio's own copy; decision `studio-boundary`).
- Urðr Studio: completion in query tabs takes the server's built-in functions from the TypeScript client's `BUILTIN_FUNCTIONS`; Studio's own `functions.json` is gone (decision `studio-boundary`).
- `ci`: a *Studio boundary* check fails pull requests that change Urðr Studio and the core (`crates/`, `spec/`) together, unless the maintainer adds the `studio: core approved` label.
- `urdr-xslt`, `urdr-xq-plan`: an `xml:base` on a stylesheet element sets the static base URI
  of the instructions and variables within it, through the new pragma `urdr:static-base-uri`,
  so that `resolve-uri`, `doc` and constructed nodes use it (X-04).
- CI: an XSLT 3.0 report job runs the W3C XSLT 3.0 suite on the visible set and, with the QT3 holdout seed, on the holdout as counts only, and shows the two pass rates side by side in the run summary; the `ci: xslt30` label forces it on (X-04).
- `urdr-xq-plan`, `urdr-xq-exec`: the pragma `(# urdr:default-collation URI #) { ... }` gives one expression its own default collation, used by comparisons, string functions, `order by`, `group by` and `default-collation()` (X-04).
- `urdr-xslt`: `[xsl:]default-collation` on any element applies to every expression inside it, comparison operators included (X-04).
- `urdr-xslt`: decimal formats, namespace aliases, dynamic calls of the system functions, the
  default collation in sorting, grouping, keys and functions, `on-multiple-match="fail"`, unions
  in patterns, more static checks and XSLT error codes; the XSLT 3.0 suite passes about 90% of
  applicable tests (X-04).
- `urdr-xslt`, `urdr-xq-exec`: `copy-namespaces="no"` and `inherit-namespaces="no"`
  take effect on `xsl:copy-of`, `xsl:copy`, `xsl:element` and literal result elements,
  through the new pragma `urdr:copy-namespaces`; a prefixed literal result element keeps
  the default namespace; elements below a copied element keep exactly their own
  namespaces (X-04).
- `urdr-engine`: stylesheets run in the server use XSLT packages stored in the `packages`
  collection of their database: `xsl:use-package` takes the highest matching version the
  user may read, for `Transform` and `fn:transform`, and kept compiled stylesheets notice a
  changed package (decision `stylesheet-packages`, X-04).
- `urdr-xslt`: more XSLT error codes: parameter defaults that do not convert (`XTTE0600`), implicitly mandatory parameters (`XTDE0700`, `XTSE3520`), `xsl:map` content (`XTTE3375`, `XTDE3365`), `xsl:copy` selecting more than one item (`XTTE3180`), grouping and merge functions in patterns (`XTSE1060`, `XTSE1070`, `XTSE3470`, `XTSE3500`), a `priority` that is not a decimal (`XTSE0530`), an unknown output `method` (`XTSE1570`), preserved whitespace in an element that must be empty (`XTSE0260`), `xsl:analyze-string` without substring handlers (`XTSE1130`) and `xsl:merge-source` attributes (`XTSE3190`, `XTSE3195`) (X-04).
- `urdr-xslt`: `xsl:global-context-item` is checked (`XTSE3087`, `XTSE3089`, `XTDE3086`, `XTTE0590`); XSLT error codes for circular variables (`XTDE0640`, `XPST0008`), unknown sort and grouping collations (`XTDE1035`, `XTDE1110`), invalid `lang` on `xsl:sort` and `terminate` on `xsl:message` (`XTDE0030`), and children of `xsl:analyze-string`, `xsl:merge` and `xsl:apply-imports` out of place (`XTSE0010`) (X-04).
- `urdr-xslt`, `urdr-xq-exec`: `xsl:evaluate` runs, through the new engine function
  `xpath:evaluate` in `urn:urdr:xpath`, which compiles an XPath expression while the
  query runs (decision `xsl-evaluate`); the XSLT runner offers `dynamic_evaluation` (X-04).
- `urdr-xslt`: add `xsl:on-empty`, `xsl:on-non-empty`, `xsl:where-populated`, `xsl:fork`,
  `xsl:assert`, `xsl:message`, `xsl:merge`, `xsl:source-document` (without streaming),
  accumulators, the namespace axis and text value templates in `xsl:text`; initial functions and initial
  template or mode parameters can be given (X-02).
- `urdr-xq-exec`: `DynamicContext::trace` takes a `TraceSink` that receives `fn:trace` output (X-02).
- `urdr-xslt`, `urdr-xml-serialize`: the principal result tree is built with the output
  definition's `item-separator`, whose whitespace is now kept; `escape-uri-attributes`
  escapes URI attribute values in NFC (X-04).
- `urdr-qt3-runner`: the XSLT runner compares `assert-serialization` files with CRLF line
  ends read as LF (X-04).
- `urdr-server`: stylesheet messages come back with the result: the text of each
  `xsl:message`, and of each failed `xsl:assert`, in `TransformMessage` frames before the
  results or the error (protocol 1.12), in `"messages"` of `POST /v1/transform?results=all`,
  as `message:` lines in `\transform`, and from `transform_with_messages` and `onMessage` in
  the clients. A request can ask for `xsl:assert` checks (`assertions`, `\assertions on`),
  which stay off otherwise (decision `transform-request`, X-04).
- `urdr-xslt`: `current-output-uri()`, from the new `TransformOptions::base_output_uri` (and `fn:transform`'s `base-output-uri`), changing inside `xsl:result-document` and empty in temporary output state (X-04).
- `urdr-xslt`: `order`, `data-type` and `collation` of `xsl:sort`, and `collation` of `xsl:for-each-group`, may be attribute value templates; a sort key of more than one item is `XTTE1020` (X-04).
- `urdr-qt3-runner`: the XSLT runner passes a test's `output/@file` as the base output URI and honours `output/@tree="no"` (X-04).
- `urdr-xslt`: `xsl:result-document` in temporary output state is `XTDE1480`, and allowed in the content of attributes, text, comments and processing instructions; `xsl:sort` and `xsl:merge-key` take their key from their content; the focus is absent in `xsl:on-completion` (X-04).
- `urdr-xslt`: stylesheet packages: `xsl:package`, `xsl:use-package` with version ranges,
  `xsl:expose`, `xsl:accept`, `xsl:override` with `xsl:original`, and abstract components,
  found through a `PackageLoader` given in `CompileOptions::packages` (X-04).
- `urdr-xslt`: a node without a parent, such as an element in a temporary tree held by a variable, now matches a one-step pattern with predicates like `b[@x]` (X-04).
- `urdr-xslt`: the `separator` of `xsl:value-of` and `xsl:attribute` is an
  attribute value template read as written, so `separator=", "` keeps its
  space (X-04).
- `urdr-xslt`: `fn:snapshot` copies a node together with copies of its ancestors, their
  attributes and namespaces, and passes items that are not nodes through (X-04).
- `urdr-xslt`, `urdr-engine`: compiled stylesheets are kept for the next
  run, known by the content of every module, so a stylesheet is compiled
  once until one of its texts changes (X-03, decision `stylesheet-cache`).
- `urdr-xq-functions`, `urdr-xml-parse`, `urdr-xdm`: new functions `urdr:unparsed-entity-uri`
  and `urdr:unparsed-entity-public-id` read the unparsed entities a document's DTD declares,
  which in-memory trees now keep (X-04).
- `urdr-xslt`: `fn:unparsed-entity-uri` and `fn:unparsed-entity-public-id` return the
  document's entities, with `XTDE1370` and `XTDE1380` (X-04).
- `urdr-qt3-runner`: the XSLT runner reads the external DTDs and entities of test source
  documents (X-04).
- `urdr-xq-functions`: `fn:format-integer` and `xsl:number` write Unicode symbol sequences such as circled digits (`①`, ⓪ to ㊿), dingbats (`❶`, `➀`, `➊`), `⒈`, `🄂` and the ideographic, Aegean, Brahmi and other symbol digits; German numbers of a million and more are spelled out, and Italian ordinals take CLDR rule set names such as `%spellout-ordinal-feminine` (X-04).
- `urdr-xslt`: a union pattern in `xsl:number count` or `from`, `xsl:key match` or `xsl:for-each-group` is tested node by node, which made numbering in a document of a few hundred sections about a hundred times faster; `current()` in those patterns is the node being tested; `xsl:number` raises `XTTE1000` when `select` does not give one node and `XTDE0030` for an invalid `lang`, applies `start-at` to `value`, and with XSLT 1.0 behaviour writes NaN as it is (X-04).
- `urdr-xslt`: `xsl:context-item as="..."` checks a template's context item (`XTTE0590`), and `accumulator-before` or `accumulator-after` with a name no accumulator has raises `XTDE3340`, also in a stylesheet without accumulators (X-04).
- `urdr-shell`: `\bind NAME [as TYPE] VALUE` and `\unbind [NAME]` give a query's external variables values, sent with every query and `\explain`, so scripts pass input safely instead of pasting it into the query text.
- `urdr-http-api`: a `PUT` of a binary resource with `Urdr-Transaction` is now a step of that transaction instead of `501`, and `GET` in a transaction returns binary resources too.
- `urdr-server`: four more `urdr.toml` settings, each with a flag: `[limits] document_size` (`--max-document-size`, the largest stored document and HTTP body, 512 MiB by default), `[limits] transaction_idle_time` (`--transaction-idle-time`, 5 minutes by default), `[indexes] build_threads` (`--index-build-threads`, threads for full-text builds and value index rebuilds) and `[log] keep` (`--log-keep`, requests kept in memory, 10,000 by default).
- `urdr-engine`: `Engine::open_with_options` and `OpenOptions`, which set the page cache and the index build threads from the moment the databases open.
- `urdr-server`: stop cleanly on SIGTERM as on Ctrl-C, so `docker stop` and `systemctl stop` close the databases instead of killing the server and leaving the next start to replay the log (30 to 80 s after a 1 GB import). The compose file gives the server 2 minutes to stop.
- `urdr-engine`: count a document read in part toward the query memory limit by its hits (8 KB each) rather than its whole size, so a lemma prefix with hits across most of a 1 GB dictionary no longer fails with `urdr:LIMT0001`.
- `urdr-engine`: a top-N prefix lookup leaves out long values whose stored start already sorts after the last of the first N, instead of reading them all; the lemma prefix `rid` at 1 GB went from 2 to 4 s to about 40 ms. `urdr-index` hands such lookups the start of a cut value (`HitValue`), and `urdr-collation` adds `FoldedBound::start_sorts_after`.
- `urdr-bench`: benchmark and comparison results record the machine they
  ran on (processor, cores, memory), and the reports print it, so a change
  of CI runner is not mistaken for a change in speed.
- `urdr-engine`: keep compiled query plans by query text (not for queries that import modules or schemas), and list the readable collections and read a database's documents in one job of its thread instead of two. An exact lookup through the server went from 0.283 to 0.266 ms at the median and from 0.92 to 0.73 ms at p99 at 1 GB.
- `urdr-index`: the path index keeps the path IDs each path expression
  matches until a new path appears, so a query no longer matches every
  known path again; exact lemma lookups through the server are about 20%
  faster, path lookups about 15%.
- `urdr-shell`: indent results in one pass. Telling mixed content apart counted the open elements again before each text, so showing a 170 KB dictionary file took 140 ms and a 5 MB one 47 s; now 26 ms and 0.6 s, with the same output.
- `urdr-nodestore`: store documents in chunks of about 4 KiB instead of
  16 KiB, and read partial documents with less work per record; prefix
  lookups on the dictionary benchmark are about 40% faster, other index
  lookups 10–25% faster, for about 3% more disk space (decision
  `chunk-size`).
- `urdr-xdm`, `urdr-xml-validate`: the process-wide list of schema-defined atomic types no longer grows with every schema compile. A type's place is freed when the type is no longer used, so validating against or importing many different schemas cannot grow the server's memory without end (security review finding L7, decision `user-type-values`). `SchemaTypeId::register` now returns a `RegisteredType` and `SchemaTypeId::get` an `Option`.
- `urdr-xq-exec`: evaluate XQuery Full Text 3.0 `contains text`, with every
  selection, positional filter and match option, thesauri and stop-word
  lists from the available documents, and score variables (FT-06). The W3C
  Full Text test suite passes at 99% and is gated at 85% in CI.
- `urdr-fulltext-core`: the `xqft` module, matching that follows the Full
  Text formal semantics; English stemming with `rust-stemmers` (FT-06).
- `urdr-xq-syntax`, `urdr-xq-analyze`: parse XQuery and XPath Full Text 3.0 (`contains text` with every selection, filter and match option, score variables, `declare ft-option`) and check its static rules; evaluation follows (FT-06).
- `urdr-qt3-runner`: run the W3C XQuery Full Text Test Suite (XQFTTS) with `urdr-xqftts`, fetched by `scripts/fetch-xqftts.sh`; unsupported-feature errors never count as passes (FT-06).
- Urðr Studio: XML files in a project are checked against the schemas they name in the browser, with Urdr's own validators compiled to WebAssembly, so the check works without a server or network; schemas come from the project, else are downloaded over https and kept (decision `offline-validation`).
- `urdr-validate-wasm`: a new crate that runs Urdr's validators (XML Schema, RELAX NG, Schematron, DTD) compiled to WebAssembly, so Urðr Studio can check documents without a server; built with `cargo xtask build-wasm` (decision `offline-validation`).
- `urdr-xml-validate`: the rules for checking a document against the schemas it names (`check`) moved here from `urdr-engine`, shared by the server and the browser; `Validate` reports are unchanged.
- `urdr-xq-plan`: the path and full-text index hooks see through variables
  bound to `fn:collection` and `fn:doc` calls (`let`, nested `let`,
  `declare variable`, function parameters, `for $d in collection(...)
  return $d//x`), to paths from them used once, and to literal search
  queries, so `let $c := collection("db/c") return ft:search($c//lemma, "x")`
  uses the index and reads only the documents with hits, as the query
  written out does. A source used on its own inside a loop stays in its
  variable. Add `inline_document_sources`.
- `urdr-engine`: read a document with more than 24 scan hits whole rather
  than in part, and answer `//*` and `//@*` scans without a value lookup
  by walking the documents: both were slower through the index.
- `docs`: record the decisions of 23 and 24 Nov 2026 that had no note: releases staying 0.x, the production limits profile, full text FT-04 to FT-07 before 1.0 (search-box syntax, lemma lists, boosts and facets, W3C Full Text resources, scoring and English stemming), the XSLT runner's line ends, unparsed-entity functions, Studio Settings and client parity priorities; and bring Studio's design language up to date with the editor, Projects, Browse, Settings, Indexes and the offline app.
- `urdr-xq-exec`: a call of a built-in function such as `sum`, `string` or `reverse` evaluated a function call or conditional in its argument twice, so recursion through such calls doubled in time at every level and a short query could run for days (security report N1).
- `urdr-server`: decision `server-limits` records the before/after
  benchmarks behind the default for running queries, now 4 per processor
  core: with 2, quick lookups under heavy load waited behind slow searches.
- `urdr-server`: limits for a public server (decision `server-limits`, security report M1, M2, M3, L1). Queries and transformations stop after 5 minutes unless the server is set otherwise (`--max-query-time`; a request can only shorten it), and at most 4 per processor core run at once (`--max-running-queries`), the rest waiting their turn. The server keeps at most 512 connections open, 64 from one address, and takes 64 requests in flight per connection (`urdr:LIMT0003` beyond). Unfinished uploads may hold 512 MiB per connection (`urdr:LIMT0004`), are dropped after 60 s without a piece (`urdr:TIME0002`), and are refused at their first piece without write access. Failed password logins on the Ratatoskr port now make the address wait as on the HTTP API, sharing one count (`urdr:AUTH0004`), and frames before login keep to 64 KiB, on WebSocket too. All limits are settings in `[limits]` of `urdr.toml`.
- `urdr-engine`: `QueryLimits::time` and `Engine::with_max_running`.
- `urdr-http-api`: `Logins` is public and `Api::with_logins` shares it with the Ratatoskr port; IPv6 addresses count by their `/64`.
- `urdr-fuzz`: a `login_messages` fuzz target for what a client can send
  before it logs in (the `Hello`, `AuthStart` and `AuthResponse` bodies
  and the SCRAM messages they carry), run nightly with the others.
- CI: the nightly run checks for new security advisories in the Rust
  dependencies (`cargo deny check advisories`) and in what the TypeScript
  client and Studio ship (`npm audit`).
- `docs`: add "Building an app in TypeScript" to the user guide: connecting with `@urdr/client` (certificates, login, every setting), queries and variables, output formats and serialization parameters, XSLT, documents and transactions, errors and reconnecting, a complete example web service and a reference of every client method.
- `urdr-protocol`: protocol 1.14 adds `CreateFullTextIndex.lemmas` and `FullTextIndexInfo.lemmas`, so clients declare full-text indexes that answer searches by lemma; the shell takes `lemmas` in `\create-fulltext-index`, and the Rust and TypeScript clients refuse it before 1.14 (FT-07).
- `urdr-fulltext-core`: a lemmatizer from Czech and Latin word lists built from open treebanks (CC BY-SA 4.0), right for 96–98% of words on the treebanks' test parts; other lists plug in with `ListLemmatizer::from_lists` (FT-07, decision `lemma-lists`).
- `urdr-xq-exec`: `ft:search`, `ft:snippet` and `ft:locate` take option `lemma`, so `nebe` finds `nebi` and `nebesa`, and option `language` for text without `xml:lang`; `ft:locate` gains an options argument (FT-07).
- `urdr-fulltext`: a full-text index can file words under their lemmas too (`FullTextDef::lemmas`, off by default), and then answers lemma searches (FT-07).
- `urdr-fulltext-core`: TEI `lb`, `pb`, `cb`, `gb` and `milestone` with `break="no"` join the word around them in full-text units, dropping whitespace and a line-end hyphen; existing full-text indexes rebuild once (FT-05, decision `fulltext-word-breaks`).
- `urdr-xq-exec`: full-text hits give their folio, column and line: `ft:snippet` has `page`, `column` and `line` attributes, and the new `ft:locate($node, $query)` lists every matching word with its place (FT-05, decision `fulltext-locations`).
- `urdr-fulltext-core`: a snippet always shows its first matching word, even when the width is small.
- `urdr-fulltext-core`: full-text search finds words by wildcard (`n?bi`, `ne*e`), fuzzy words (`vesmyr~`, `vesmyr~1`) and proximity (`"nebe země"~5`, `nebe NEAR/5 země`), with and without an index; the walk over the index's words seeks past words that cannot fit (FT-04, decision `fulltext-search-syntax`).
- `urdr-xq-exec`: `ft:search` takes option `boost`, a map from unit names to factors that weigh their scores; facets are an XQuery `group by` over the hits (FT-04, decision `fulltext-boost-facets`).
- `urdr-bench`: the dictionary benchmark measures proximity and fuzzy searches (FT-04).
- `urdr-studio`: the desktop app (`clients/desktop`, Tauri) runs Urðr Studio without a server on macOS, Windows and Linux. It connects to servers from native code, so they need no `--allow-origin`; trusts a self-signed certificate once the user accepts its fingerprint, and warns when it changes; and opens projects in folders on every system. `desktop.yml` checks it and builds unsigned installers, signed once the Apple secrets are set (`docs/studio/desktop.md`, ST-15).
- `@urdr/client`: `connectWebSocket` takes `openSocket`, to open the socket another way than the standard `WebSocket` (ST-15).
- `urdr-studio`: releases attach the offline Studio, which runs without a server, as `urdr-studio-app-VERSION.zip`, and `docs/studio/running.md` says how to publish it (ST-13 part 4).
- `urdr-studio`: Query's explorer is split into sections, the project's
  files, In the database and History, each collapsing to its head; they
  share the height, resize by the line between them, reorder by dragging
  their heads, and Studio remembers the layout (ST-13).
- `@urdr/client`: import a folder tree with `importFiles`, and from disk in Node.js with `importPath`, as `urdr import` does: sub-folders become sub-collections, XML, schemas and stylesheets are stored as XML and query files byte for byte, with bulk mode, compaction, progress and stop (decision `folder-import`).
- Studio: **Upload folder** in a collection imports a folder from the computer into it, with progress, Stop and a summary of what was stored, skipped and failed (decision `folder-import`).
- `studio`: menus and drop-downs highlight the item under the pointer, as desktop
  menus do; the project switcher no longer keeps the open project highlighted, which
  is marked by its check.
- `studio`: one **+** opens a new workbench tab in place of separate query and
  stylesheet buttons. The tab's language follows its text (a stylesheet makes it
  XSLT) and can be picked in the status line, as in VS Code.
- `urdr-client`: tests for what the client reports when the network or server fails: nobody listening, no answer within the time limit, a hang-up during the handshake, bad CA files and server names, and a server that goes away mid-session.
- CI: a nightly job measures test coverage of the Rust workspace and the TypeScript client, writes a table per crate to the run summary and charts the trend (decision `coverage-tracking`, `docs/testing/coverage.md`).
- `urdr-xq-plan`: `EXPLAIN` labels set operations `SetOperation union` (and
  `intersect`, `except`) instead of the all-lowercase `setoperation union`;
  new tests cover the label of every kind of operator.
- `urdr-server`: tests for the binary's start-up: `urdr init` with and without a password, `urdr.toml` with flags winning over it, the request log file and metrics listener, refused configurations, and a clean stop on Ctrl-C.
- `urdr-shell`: unit tests for the interactive prompt: Tab completion of commands and XQuery words, when Enter runs a statement, the prompt with a context document and an open transaction, and where history is kept.
- Studio: an end-to-end test for projects kept in a folder on disk: new files and folders, a taken name, renaming files and folders, refusing a kind the folder cannot hold, and deleting a folder, with files Studio does not show left untouched.
- TypeScript client: `connect` and `connectWebSocket` give up after 30 s by default (`connectTimeoutMs`, `0` for no limit) with `ConnectTimeoutError` when a server accepts the connection but never answers, as the Rust client does; before, they waited forever.
- TypeScript client: live tests for what `connect` and requests report when the network or server fails: nobody listening, a hang-up during the handshake, a certificate for another host name, and a server killed mid-session.
- CI: the QT3 and XSLT 3.0 jobs fail a pull request that breaks a test case passing on `main`, comparing with a list each `main` run records (decision `conformance-guard`, `docs/testing/conformance-guard.md`).
- Studio: the Guides list names pages by the guide README's short link
  text ("Load a TEI corpus" instead of "Tutorial: load a TEI corpus and
  find your way around it"), lines page names up with group names, and
  leaves a little space around groups.
- Guide: the README's contents list (and so Studio's Guides list) puts
  the start pages together, then Tutorials, Querying, Running a server and
  Building an app in TypeScript, and gathers Urdr's own functions, Error
  codes and How Urdr is measured under a new Reference group.
- `studio`: Settings › Users lists users with avatars, role chips, a filter, a "no access" mark and, for administrators, each user's last sign-in. A user's panel turns roles into switches, sets their own level per database and collection in an access table that shades what their roles already give, and switches server-wide rights. New user can generate a password and pick roles. Settings › Roles shows each role's members and what it allows, with the built-in admin role first; a role's panel adds and removes members, sets levels in the same table and duplicates the role (ST-06).
- `studio`: Admin becomes Settings, grouped into You and Server. My account shows the user's level on each database and their server-wide rights, with the role each comes from when Studio can tell, password and log out, and, for administrators, recent sign-ins from the server log. A new Studio section sets the theme, recolours or forgets saved servers and clears the query history (ST-06).
- `urdr-xml-validate`: the Unique Particle Attribution check reads each set
  of states once, and the reader checks each distinct content model once, so
  TEI's `tei_all.xsd` compiles in about 0.4 s instead of about a minute
  (SA-01). The previous check stays as a test reference.
- `urdr-client`: back up, list, restore and delete backups, read the
  server's metrics, and list and manage the schema sites and copies, as
  the TypeScript client does (decision `tool-parity`).
- `urdr-shell`: `\backup`, `\backups`, `\restore`, `\delete-backup`,
  `\log`, `\metrics`, `\schemas`, `\add-schema-site`,
  `\remove-schema-site`, `\refresh-schemas` and `\forget-schemas`
  (decision `tool-parity`).
- `urdr-engine`: pass the schema sites to `execute_document` too, so `main`
  compiles again after the schema-import and raw-output changes met.
- `urdr-client`, `urdr-engine`, `urdr-shell`: `urdr import`, `\import` and `import` store schemas and stylesheets as XML and XQuery and XPath files byte for byte, not only `.xml` files, as Studio and the TypeScript client do (decision `folder-import`).
- `urdr-http-api`: `POST /v1/query?output=raw` answers with the whole result
  serialized as the query declares (`output:method` html, text and so on)
  and its media type; `GET /v1/health` says the server is up, without a
  login (decision `http-scope`).
- `urdr-engine`: `Session::execute_document` and
  `Transaction::execute_document` serialize a query's whole result as one
  document, with its method and media type.
- `urdr-server`: HTTP API requests are written to the server's request log
  (protocol 1.13, `ServerLogEntry.transport`, `http_method`, `http_path` and
  `http_status`), each as the Ratatoskr request that does the same
  (decision `http-scope`). `@urdr/client` reads the new fields.
- `urdr-shell`: `\log` shows an HTTP API request's method, path and status.


## 0.3.1

- `urdr-studio`: with reduced motion, the login screen's still ink frame appears at once instead of fading in, and the ink's end-to-end test no longer lets the moving page slow down the reduced-motion one.
- `urdr-xq-plan`: in sequence-type subtyping, every element type derives from `xs:anyType`, so `element(e)` is a subtype of `element(*, xs:anyType?)` in function types, and `element(*, T1)` is a subtype of `element(*, T2)` when `T1` derives from `T2` (SA-06).
- `urdr-xq-functions`: `fn:deep-equal` compares the typed values of attributes and of elements with simple content, and elements only when their types have the same content variety, which `urdr_xdm::SchemaType::content_variety` now gives (SA-06).
- `urdr-xq-exec`: `validate strict` raises `XQDY0084` for an element without a top-level declaration even when the element has `xsi:type`, as XQuery 3.1 §3.21.1 requires (SA-06).
- `urdr-xq-plan`: `schema-element(N)` no longer matches elements named like abstract members of `N`'s substitution group, only its actual members (SA-06).
- `urdr-engine`: `ft:search` with a full-text index now uses the default
  value of an external variable the request leaves out, instead of
  finding nothing; a default that is not a literal is searched directly.
- `urdr-xq-analyze`: calling an unknown `ft:` function, such as eXist-db's
  `ft:query`, fails with an `XPST0017` message that names `ft:search`,
  `ft:score` and `ft:snippet` and shows how to rewrite `ft:query`.
- `docs`: add a Tutorials group to the user guide: loading a TEI corpus,
  full-text search (with notes for eXist-db users), RELAX NG and
  Schematron checks, XSLT to HTML, and Studio projects, each run against
  a real server. The full-text page now says when an index is not used,
  and the validation page no longer suggests `unparsed-text` for compact
  RELAX NG on the server.
- `urdr-studio`: XQuery and XPath files stored in a database open again from Browse ("Open in editor", the preview's pencil or a double-click) in a query tab that runs them and saves them back byte for byte, with the same version check and read-only rule as document tabs. Browse previews them and lists them as XQuery or XPath, and Upload takes them (stored as binary resources) as well as schemas and stylesheets.
- `urdr-engine`: fix updates whose targets an index scan finds, such as
  `replace value of node doc('db/c/t.xml')//c with 'X'`, saving only the
  matched nodes and their ancestors and losing the rest of the document.
  Queries that change stored nodes in place now read their documents
  whole, and the engine refuses (`urdr:NIMP0001`, nothing changed) to
  save a document it read only in part.
- `urdr-xq-plan`: add `changes_nodes_in_place`.
- `urdr-studio`: the Context and Source document forms suggest databases,
  collections and documents as the user types, one level at a time.
- `urdr-studio`: query tabs mark syntax and static errors a moment after
  typing stops, by asking the server to explain the query, with plain
  words for common slips and a hint when `ft:search` is given an element
  as its query (decision `live-query-check`). Checks wait longer when the
  server is slow, cancel when the text changes, and stay out of Logs.
- `urdr-studio`: the editor's right-click menu runs, explains, copies and
  comments the query, and leads from a path in `collection("…")` or
  `doc("…")` to Browse or the query's context; result items, and
  databases on Home, get menus; Browse copies `collection()` and `doc()`
  calls and a collection's query.
- `urdr-xq-exec`: `fn:json-to-xml` with `validate: true()` validates the result against the schema for the XML representation of JSON, the in-scope one when the query imports it and otherwise W3C's schema built in, rejecting duplicate keys by default. It no longer raises `FOJS0004` (SA-06).
- `urdr-xq-exec`: the result of `fn:analyze-string` is validated against the schema for it, the in-scope one or W3C's built in, so its elements and `@nr` attributes are typed (SA-06).
- `urdr-studio`: queries and stylesheets save into the open project with
  Save to project (or Ctrl+S), and a stored document's tab saves a copy; a
  file renamed to another kind's extension, such as `.xsd` to `.xq`, opens
  as that kind, with a warning while its text does not fit (ST-D25); the
  history under the project's files can be dragged taller and minimized;
  project cards show their buttons in a row of their own (ST-13).
- `studio`: the editor's find and replace bar uses Studio's own fields, buttons, checks
  and sizes instead of CodeMirror's default panel.
- `studio`: validation dots in the editor gutter are whole, centred dots instead of
  clipped half circles, and Admin in the rail shows a cog with square teeth instead of a
  gear that looked like the sun icon.
- `studio`: the title-bar search and the Guides filter glow only around their outer box
  on focus, not around the input inside it as well.
- `urdr-studio`: a stylesheet tab that holds an XML Schema, RELAX NG or
  Schematron schema no longer runs it as XSLT (which failed with a puzzling
  XTSE0150); Messages says it is a schema and how to check documents
  against it instead.
- `urdr-studio`: database and collection bookmarks in a project open by a
  chevron to list their collections and documents, read live, and the
  documents open in tabs from there (ST-13).
- `docs`: add an XQuery Update tutorial to the user guide (correcting
  the sample letters, transactions, write conflicts), and let the
  validation tutorial's RELAX NG grammar allow a date's text.
- `urdr-studio`: the browser's Back and Forward buttons move between
  Studio's pages, Browse's databases and collections and the guide pages,
  kept in the address's hash; a reloaded address opens its place after
  the login (decision `studio-history`).
- `urdr-xml-validate`: an element whose children do not fit its content
  model no longer hides the other errors inside it; one XSD check now
  reports the problems of its children before, in and after the misfit
  (SA-03).
- `urdr-server`: login tokens over Ratatoskr (protocol 1.9): `CreateToken`, `RevokeToken` and the `TOKEN` login, sharing the HTTP API's bearer tokens; a new password ends them for good (decision `login-tokens`).
- `urdr-client`, `urdr-shell`, `@urdr/client`: make, use and revoke login tokens: `create_token`, `revoke_token` and `ConnectOptions::token`; `\token`, `\revoke-token` and `URDR_TOKEN`; `createToken`, `revokeToken` and the `token` credential.
- `urdr-studio`: a page reload no longer logs you out. Studio keeps a login token in the tab, renews it while open and revokes it on Disconnect; the password is never kept.


## 0.3.0

- `docs`: user guide pages "Error codes", what each `err:` and `urdr:`
  code means and what to do about it, and "Urdr's own functions", the
  `ft:`, `validate:` and `urdr:` functions in one place. New
  `docs/internals/README.md`: a map of the crates by layer, linked to
  their pages, and the path of one query from the socket to the disk.
- `docs`: internals pages for the engine (`docs/engine.md`: sessions,
  one worker thread per database, how a query and an update run, schema
  downloads) and the server (`docs/server-internals.md`: ALPN routing,
  channel binding, connection tasks and back-pressure, logs and
  metrics) and the HTTP API (`docs/http-api-internals.md`: the route
  table, Basic logins against SCRAM credentials, tokens, transactions
  without a connection) and XSLT (`docs/xslt.md`: how stylesheets
  compile into the shared XQuery tree) and Studio
  (`docs/studio/architecture.md`: the editor, completions, what stays in
  the browser, the bundled guide), linked from `docs/internals/README.md`.
- `docs`: configuration reference: the `--allow-schema-host` and
  `--max-schema-size` flags and the `[schemas]` keys.
- `docs`: user guide: RELAX NG and Schematron checks in queries
  (`validate:rng`, `validate:schematron`) and `\describe-schema`, with
  checked examples; "What works today" no longer says RELAX NG is Rust
  API only.
- `urdr-xq-exec`: `group by` finds a row's group through a hash of its keys instead of comparing the row with every group, so grouping many distinct strings or numbers is no longer quadratic. QT3 `Catalog007`, which groups the suite's 31,821 test names, drops from about 57 s to under 2 s.
- `urdr-xslt`: `fn:transform` takes every option but packages: `initial-function` and
  `function-params`, `template-params`, `tunnel-params`, `serialization-params` (merged
  with `xsl:output`), `requested-properties` (`FOXT0001` for a property Urdr does not
  have) and `post-process`. A failing stylesheet raises its own XSLT error code instead
  of `FOXT0003`; `source-node` makes the root of its tree the global context item;
  `stylesheet-text` has no base URI unless `stylesheet-base-uri` gives one;
  `static-base-uri()` in a stylesheet is the base URI of its module; and
  `system-property('xsl:supports-namespace-axis')` is `yes`.
- `urdr-qt3-runner`: QT3 runs with `fn-transform-XSLT` and `fn-transform-XSLT30`; a
  source with a URI has that URI as its base and document URI, and `fn:doc` of a
  collection document's URI gives that document (`collection-009`).
- `urdr-xq-update`: renaming an element raises `XUDY0023` when its new name gives a prefix it inherits from its parent another URI. `urdr-qt3-runner`: an XQUTS state that lists both results and errors accepts either, and `XML` results are compared as documents. XQUTS: all 712 applicable tests pass.
- `urdr-studio`: when the server validates a document against its DTD
  (protocol 1.7), Studio leaves the DTD's ID and IDREF checks to it, so
  a missing IDREF target is listed once (ST-14).
- `urdr-studio`: document tabs check ids and references as you type, with
  no schema needed: duplicate or malformed `xml:id` and DTD `ID` values,
  DTD `IDREF`/`IDREFS` values and TEI pointers (`#id`) naming ids no
  element has, listed under Problems as References. Attributes that
  refer to ids suggest the document's ids (ST-11).
- `urdr-studio`: the login screen's left half is now marbled ink in the references' viridian: green bands with deep blue pools and fine combed hairs, drifting slowly. A click gently turns the curves and a drag pulls and curls them; they drift back on their own. The ink is a reusable component (`Ink`) for the desktop app's splash screen too. It draws on the GPU at most 30 frames a second while idle, gets simpler on slow machines and stops drifting when even that is too slow (presses still move it); it holds still with reduced motion or without WebGL2. It replaces the particles.
- `urdr-xq-exec`: construction mode `preserve` is the default, as the specification says: constructed elements are `xs:anyType` and copies keep their type annotations, typed values and `nilled`, `is-id` and `is-idrefs` properties, with `XQTY0086` for a QName that would lose its namespaces. `declare construction strip` and stylesheets still build untyped trees (SA-06).
- `urdr-xml-validate`: `is-id` and `is-idrefs` follow the typed value, so a
  list of `xs:ID` holding two values is no ID and a union's `xs:IDREF`
  member counts; `xsd::builtin_schema` gives the schema of no schema
  documents, with the `xsi:` attributes, which `validate lax` and
  `validate type` use when no schema is in scope (SA-06).
- `urdr-xq-plan`: casts to union types return a value of a member type
  unchanged and keep a QName's own namespace; constructor functions of
  schema simple types are function items (`t:T#1`, `fn:function-lookup`)
  with their signatures; unions are subtypes of types that admit all
  their members, in function types too; `schema-element()` accepts the
  member types of a pure union; namespace-sensitive unions and lists
  refuse untyped values (`XPTY0117`) (SA-06).
- `urdr-xml-validate`: lax assessment and attribute wildcards know the
  `xml:` attributes without an import, so `xml:id` is an ID in
  `validate lax` (SA-06).
- `urdr-xml-validate`: the validated tree leaves out the whitespace between
  the children of element-only content, as construction from a PSVI does
  (SA-06).
- `urdr-xq-functions`: `fn:string-length` and `fn:normalize-space` with an
  argument atomize it, so element-only content raises `FOTY0012`; the forms
  without an argument, also as `#0` function items, take `fn:string(.)`
  (SA-06).
- `urdr-protocol`: protocol 1.6 stores and fetches binary resources:
  `StoreDocument.kind` and `ResourceDone.kind`, also in transactions. The
  Rust client gains `store_binary_if` and `retrieve`, `urdr shell` gains
  `\store-binary` (and `\get` fetches either kind), and the TypeScript
  client gains `storeBinary` and `retrieve` (decision `binary-store`).
- `urdr-studio`: projects keep bookmarks to databases, collections and
  documents; a stored document can be copied into a project, and an XML
  or XSLT file saved to a database, linked to it, with a checked save
  that asks before replacing a changed document (ST-13 part 2).
- `urdr-studio`: keep a project in a folder on disk (Chrome and Edge): open a folder as a project, or move a browser project into one; files changed on disk are picked up, and Studio asks before writing over them (ST-13).
- `urdr-studio`: a Projects page lists projects with an icon and colour from
  curated lists; Query shows one open project at a time, with tabs of its
  own (ST-13 part 1, decision ST-D23).
- `urdr-studio`: XQuery and XPath project files are saved to a database
  byte for byte, as binary resources, with the same linked, checked save
  as XML files; stored ones can be copied into a project (ST-13,
  decision `binary-store`).
- `urdr-studio`: a project can be exported as a zip and imported back,
  with its folders, icon, colour, bookmarks and links; any zip of text
  files imports as a project (ST-13 part 3).
- `urdr-studio`: no coloured line sits on a rounded corner any more: focus is
  a soft glow around a control with a neutral border, a picked swatch shows
  its check, the open project card and editor problems are tinted, and
  `npm run check-css` fails on a coloured border, outline or ring.
- `urdr-studio`: Studio behaves as a desktop app: controls keep the arrow
  pointer (the hand only on real links), hovers fill rather than underline,
  held controls show a pressed state, and the interface's own words cannot
  be selected while fields, editors, results and tables can.
- `urdr-studio`: the guides highlight every code block by its language
  (XQuery, XPath, XML, XSLT, shell, TOML, JSON, TypeScript, Rust), and
  `urdr>` and `$` sessions with their prompts, commands, queries and
  output; the editor draws the selection under the text, so selected words
  stay readable.
- `urdr-studio`: icons say what they act on: every "New …" and "Save to
  database" shows its thing with a badge (+, save, link, open, check),
  Browse uses the database icon, Projects its own, stored documents the
  XML icon everywhere and schema sites a globe; written into the design
  language.
- `urdr-studio`: the tag matching the one at the cursor, matching brackets
  and the other places of a selected word are tinted in their own syntax
  colour instead of grey and CodeMirror's green.
- `urdr-studio`: inputs in dialogs take the dialog's full width (the name
  dialogs' inputs were narrow), and short related fields share a row in two
  columns through the new `FieldRow`, written into Studio's design language.
- `urdr-protocol`: protocol 1.5 adds `DescribeSchema`, which answers a
  document's XML Schema or RELAX NG schema as an outline of elements,
  attributes and values (decision `describe-schema`); the Rust and
  TypeScript clients offer it as `describe_schema` and `describeSchema`,
  and `urdr shell` as `\describe-schema` and `\describe-schema-file`.
- `urdr-studio`: document tabs suggest the elements, attributes and values
  the document's schema allows (ST-11 part 2).
- `urdr-security`, `urdr-engine`: schemas on plain `http:` from listed sites
  are downloaded when the user agreed, told the dangers; protocol 1.8 adds
  `allow_http` to `Validate` and `DescribeSchema`, and `http_schemas` to their
  answers, listing plain `http:` schemas not downloaded so a client can ask.
  Copies downloaded over plain `http:` are marked (`SchemaCopy.plain_http`)
  and, once kept, used by everyone (SA-08, decision `schema-sources`).
- `urdr-shell`: `\http-schemas on|off` and `--allow-http-schemas`, with the
  warning. `urdr-client`: `set_allow_http_schemas`. `@urdr/client`:
  `allowHttp`, `httpSchemas` and `SchemaCopy.plainHttp`. `urdr-http-api`:
  `allow_http` and `http_schemas` on `/v1/validate`.
- `urdr-studio`: asks once per project, explaining the risk, before schemas
  are downloaded over plain `http:`, keeps the answer in the project (editable
  in its Edit dialog), and marks plain `http:` copies in Admin › Schema sites.
- `urdr-engine`: `Validate` checks every schema a document names in its own
  language: RELAX NG in XML or compact syntax with the Schematron rules a
  grammar embeds (as TEI's `tei_all.rng` carries them), ISO Schematron with
  its `xml-model` phase, and DTDs from the DOCTYPE, besides XML Schema. RELAX
  NG, DTDs and their includes and external entities come from the database
  (DTDs and compact syntax as binary resources) or from listed schema sites,
  like XSD. Issues say their language and severity, Schematron advice leaves
  a document valid, and every language reports paths in one form (SA-08).
- `spec/protocol`: protocol 1.7 adds `ValidationIssue.language`,
  `ValidationIssue.severity` and `ValidationReport.languages`.
- `urdr-shell`, `urdr-client`, `@urdr/client`, `urdr-http-api`: show and
  return each issue's language and severity and the languages checked.
- `urdr-studio`: Schematron advice shows as a warning in Problems, and RELAX
  NG and DTD errors as errors.
- `urdr-fulltext-core`: new layer-2 crate with the storage-free part of full-text
  search (analyzers, definitions, unit reading, matching, BM25 ranking, snippets).
  `urdr-fulltext` re-exports it and keeps the inverted index. The query engine
  (`urdr-xq-exec`, `urdr-xq-functions`) now depends only on the new crate, so it
  builds without the storage engine, including for WebAssembly.
- `urdr-xq-exec`: read the system clock only when a query asks for the current
  date or time, and fail with `urdr:NIMP0001` instead of panicking on a platform
  with no clock (WebAssembly in a browser) when the host gives no time.
- `urdr-xslt`: add `TransformOptions::current_datetime`, so a host can supply the
  current date and time to a stylesheet.
- `urdr-xq-analyze`: in XQuery 1.0, importing a library module whose public signatures use `schema-element()` or `schema-attribute()` needs those declarations in scope (`XQST0036`), as it already did for types (SA-06).
- `urdr-xq-analyze`: a one-argument function declared with the name of a simple type of the in-scope schemas clashes with its constructor function (`XQST0034`) (SA-06).
- `urdr-studio`: an installable offline app, built to `dist-app` by `npm run build`: it opens projects and the editors without a server or network, with the login and the projects together on its start screen; running, schema checks and database suggestions wait for a login (ST-13 part 4).
- `urdr-xq-plan`, `urdr-xq-exec`: the pragma `(# urdr:xpath1-compatibility yes #) { … }`
  (or `no`) turns XPath 1.0 compatibility mode on or off for one expression. `urdr-xslt`
  uses it for elements whose `[xsl:]version` differs from the stylesheet's, so a
  `version="1.0"` instruction in a 2.0 stylesheet follows the XPath 1.0 rules
  (QT3 `fn-transform-72`).


## 0.2.1

- `studio`: the page no longer grows a window's height of empty space below the
  app once an editor opens, so it never scrolls as a whole (ST-08).
- `ci`: the Release workflow builds its tests with line tables only, as CI does, so the Linux test job no longer runs out of disk while linking (P1-26).
- `urdr-engine`: download schemas named by an `https:` location hint from the
  sites an administrator lists, once, and keep the copy for every later check;
  unlisted sites, plain `http:` and addresses inside the server's network are
  refused with `urdr:PERM0001`, downloads have size and time limits (SA-08).
- `urdr-security`: the list of schema sites and the public-address check (SA-08).
- `urdr-server`: `[schemas] hosts`, `--allow-schema-host` and
  `--max-schema-size` (SA-08).
- `urdr-engine`: administrators add and remove schema sites while the server
  runs; the server keeps them, and the configuration's stay fixed (SA-08).
- `urdr-protocol`: protocol 1.4 adds `ManageSchemas` and `SchemaState` (frame
  types 95 and 112) to list the schema sites and downloaded copies, add and
  remove sites, and refresh or remove copies (SA-08).
- `urdr-studio`: **Admin › Schema sites** for administrators (SA-08).
- `docs`: move the guide's maintenance notes and sync marker out of
  `docs/guide/` to `docs/user-guide-maintenance.md`, so Studio's Guides
  page no longer shows them.
- `urdr-studio`: VS Code's editing keys in the editor: brackets and quotes
  in pairs that wrap a selection, Emmet abbreviations on Ctrl/⌘E, tag pairs
  renamed together, comment toggling, line moves and copies, several cursors,
  find and replace and go to line (ST-12, decision ST-D14).
- `urdr-studio`: suggestions while typing in the editor, as a drop-down with
  the highlighted entry previewed as ghost text: keywords, the server's
  built-in functions, the query's variables and functions, and databases,
  collections and documents inside `collection()` and `doc()` in query tabs;
  element, attribute and value names the document already uses in document
  tabs (ST-11).
- `urdr-xq-functions`: `BuiltinFunction::arities_in`, `variadic_from` and
  `Namespace::prefix`, and a test that keeps Studio's list of functions
  current (ST-11).
- `studio`: the editor's panel has its soft border all the way round again:
  rounded top corners beside the tabs, a top edge next to them, the open
  tab outlined along its sides and curves, and rounded bottom corners
  (ST-08).
- `docs`: record decisions `studio-backends` and `server-settings`, taken
  after an audit of what Urðr Studio can do on its own.
- `docs`: record decisions `tool-parity`, `http-scope`, `stored-modules` and
  `access-methods`, taken after an audit of what works without Urðr Studio,
  and add the tool-parity rule to `CLAUDE.md`.
- `urdr-xq-update`: updates follow `copy-namespaces no-inherit`. Inserted and replacing nodes no longer take the namespaces of their new parent, and a binding an update adds to an element no longer reaches its descendants. Inserted and replacing content is copied in the prolog's `copy-namespaces` mode, so `no-preserve` drops its unused namespaces. XQUTS: 705 of 712 applicable tests pass (from 692).
- `urdr-xq-exec`: `castable as` raises the error of an operand that cannot be atomized (`FOTY0013` for a map or function item) instead of answering false, and `fn:number` does the same. In XQuery 1.0 mode, an untyped value passed as a user function's `xs:QName` argument is `XPTY0004`, and an option name without a prefix is `XPST0081`.
- `urdr-xml-validate`: DTD validation with `dtd::validate`, checking the validity constraints of XML 1.0 against the declarations that `urdr-xml-parse` now keeps (`doctype::DocumentType`, `parse_document`); 956 of 957 validity tests of the XML conformance suite pass (SA-10, decision `dtd-validation`).
- `urdr-studio`: the login screen's left half is now a viridian shimmer, a soft drifting glow seen through fine twinkling grain, instead of the marbled ink. A press or a drag swirls it rather than pushing out a round hole. The glow is drawn at an eighth of the resolution each way, so the shimmer renders at full resolution for about a quarter of what one full-resolution pass would cost.
- `urdr-studio`: Projects: your own XQuery, XPath, XML and XSLT files, in
  folders, kept in the browser apart from the database, opened in workbench
  tabs and run as their kind (ST-13 part 1, decision `studio-projects`).


## 0.2.0

- `urdr-protocol`: protocol 1.3 adds `ReadMetrics` and `Metrics` (frame types 93 and 94), which give administrators the server's counters (PR-03, decision `server-metrics`).
- `urdr-server`: answer `ReadMetrics` for administrators, and leave successful reads out of the request log (PR-03).
- `@urdr/client`: `readMetrics()` (PR-03).
- `urdr-studio`: the Logs page shows the server's metrics to administrators under Metrics (PR-03).
- `urdr-engine`: every database records its data-format version; opening one of another version fails with `urdr:STOR0002`, and `Engine::upgrade` backs old databases up and copies them into the current format, one step at a time (PR-01, decision `format-upgrade`).
- `urdr-txn`: `Database::compact_into_mapped` passes every record through a function on its way into the copy, for upgrade steps (PR-01).
- `urdr-server`: `urdr upgrade` (with `--check`) and `urdr serve --upgrade` bring databases to the current data format (PR-01).
- `urdr-server`: write the server's own events to standard error as text or, with `--log-format json`, JSON lines, filtered by `--log-level` (PR-02, decision `diagnostic-log`).
- `urdr-server`: count connections, requests, logins and HTTP API requests with their durations, and serve them with database sizes to Prometheus on an opt-in `--metrics-listen` address (PR-03, decision `server-metrics`).
- `urdr-engine`: queries can call `fn:transform`; stored stylesheets, their imports and the documents they name are read from the databases when the call runs, with the caller's permissions and the query's limits (X-03, decision `fn-transform`). `urdr-xslt` gains `call_transform` for hosts, and `urdr-xq-exec` a `Transformer` hook.
- `urdr-engine`: run XSLT stylesheets on the server with `Session::transform`: a stored or sent stylesheet over a stored or sent document, with imports and `fn:doc` resolved in the database and every `xsl:result-document` returned (X-03, decision `transform-request`).
- `urdr-protocol`: `Transform` and `TransformOutput` in protocol 1.1; `urdr-server` answers them, and `urdr-client` and `@urdr/client` gain `transform`.
- `urdr-http-api`: `POST /v1/transform` answers with the principal result and its media type, or every result with `?results=all`.
- `urdr-shell`: `\transform` and `\transform-save`.
- `urdr-shell`: `\validate` and `\validate-file` check documents against XML Schema; `urdr-http-api`: `POST /v1/validate` (decision `validate-request`).
- `clients/studio`: run update queries in the workbench and see how many documents each run changed; begin a transaction in a query tab, then commit or roll back its runs; write conflicts and other transaction errors explained in plain words (ST-09).
- `clients/typescript`: `Client.stream` returns the run's summary when it ends, with `documentsChanged`; `Transaction.stream` streams a step; `Client.supportsUpdates` says whether the server runs update queries (ST-09).
- `urdr-studio`: stylesheet tabs run XSLT on the server, with a source document, parameters, every `xsl:result-document` output and an HTML preview; Browse's "Check against schema…" checks a document, collection or database against its schemas (ST-10, decision `studio-transform-check`).
- `urdr-client`: `Client::begin` opens a `Transaction` (protocol 1.2). Its queries, stores, retrievals and deletes see each other's changes until `commit` saves them all at once or `rollback` throws them away. `QueryResult::documents_changed` says what an update query changed (U-06).
- `urdr-shell`: `\begin DB`, `\commit` and `\rollback`. While a transaction is open, queries, `\store`, `\get` and `\delete` run in it, and the prompt shows `[txn DB]`. Update queries print how many documents they changed (U-06).
- `docs`: record Martin's decisions on update query conflicts, failed transaction steps, wire transaction scope, the HTTP transaction header and client transaction objects (U-D6 to U-D10).
- `urdr-engine`: update queries create, replace, delete and move whole stored documents with `fn:put`, `urdr:delete-document` and `urdr:rename-document`, in the same transaction as their other changes; naming one document in two of them fails with `urdr:UPD0001` (U-04, decisions U-D4 and U-D6).
- `urdr-catalog`: `Catalog::move_document` moves a document to another name or collection, keeping its ID and moving its index entries (U-04).
- `urdr-xq-analyze`, `urdr-xq-plan`, `urdr-xq-exec`, `urdr-xq-update`: the updating functions `urdr:delete-document` and `urdr:rename-document` in namespace `urn:urdr`, prefix `urdr`; without a static base URI, `fn:put` keeps its URI as written (U-04).
- `urdr-catalog`: a crash test cuts the transaction of an update query (new version, move, deletion, new document) off at random moments and finds it all there or all absent, index entries included (U-04).
- `urdr-http-api`: transactions across requests. `POST /v1/databases/{database}/transactions` begins one. Document requests and queries that send its id as `Urdr-Transaction` are its steps. `POST /v1/transactions/{id}/commit` saves them all at once and `DELETE /v1/transactions/{id}` throws them away. Write conflicts answer `409` with `urdr:TXN0001`. Query answers carry `Urdr-Documents-Changed` (U-06).
- `urdr-engine`: `Engine::transaction_timeout` (U-06).
- `urdr-nodestore`: store an edited document as a new version whose surviving nodes keep their labels; inserted nodes get careted labels stamped with the version, so no label is ever reused (U-03).
- `urdr-nodestore`: unchanged nodes of a new version keep their entity references, CDATA sections and written forms, and the document keeps its declarations and outer whitespace (U-03, invariant 21).
- Protocol 1.2 (spec): transactions over Ratatoskr. `Begin`, `TransactionBegun`, `Commit` and `Rollback` (frame types 32 to 35), a `transaction` field on `Execute`, `StoreDocument`, `RetrieveDocument` and `DeleteDocument`, `ResultEnd.documents_changed`, `XQUF30` in `Welcome.languages`, and the errors `urdr:TXN0001` to `urdr:TXN0003` and `urdr:UPD0001`. A transaction belongs to its connection and is rolled back when it closes (U-06, decision U-D8). `urdr-protocol` and the TypeScript client encode and decode the new messages; servers keep offering 1.1 until they implement them.
- `urdr-xq-update`: pending update lists, their checks and applying them to in-memory trees; `urdr-xq-exec` runs XQuery Update expressions, `copy … modify … return`, `transform with`, updating functions and `invoke updating`, and returns the list from `evaluate_updating` (U-02).
- `urdr-xq-exec`: `fn:put` (XQuery Update), copies that follow `copy-namespaces`, and `XUDY0021` for elements the updates detach; `urdr-xq-update` follows stored nodes into the new tree (U-02). 692 of 712 applicable XQUTS tests pass.
- `urdr-engine`: XQuery Update queries change stored documents: each changed document is saved as a new version in one transaction, with its indexes, after a check that nobody changed it since the query read it (`urdr:TXN0001`); `Session::execute_update` reports how many documents changed (U-04).
- `urdr-catalog`: `Catalog::update_xml` stores a new version of a document and replaces its index entries (U-04).
- `urdr-xq-update`: `document_version` gives the next version of a document as events, with the node each node comes from (U-04).
- `urdr-xq-syntax`, `urdr-xq-analyze`: parse the XQuery Update Facility 3.0 syntax (`insert`, `delete`, `replace`, `rename`, `copy … modify … return`, `transform with`, `invoke updating`, `%updating`, `declare revalidation`) when the Update feature is on, and check its static rules (`XUST0001`, `XUST0002`, `XUST0003`, `XUST0026`, `XUST0028`, `XUST0032`, `XUST0033`) (U-01).
- TypeScript client: speaks protocol 1.2. `begin(database)` gives a `Transaction` with `query`, `queryJson`, `storeDocument`, `retrieveDocument` and `deleteDocument` steps, which `commit()` saves together and `rollback()` throws away. `UrdrError.isWriteConflict` marks `urdr:TXN0001`, and `QueryResult.documentsChanged` says what an update query changed (U-06).
- `urdr-engine`: `Session::begin` gives a `Transaction` that stays open across calls: stores, deletions, retrievals and queries (updating ones too) see each other's changes and commit together or not at all. Write conflicts with open transactions fail with `urdr:TXN0001`; a transaction idle for longer than `Engine::with_transaction_timeout` (default five minutes) is rolled back, and later calls get `urdr:TXN0003` (U-05, decisions U-D1 and U-D7).
- `urdr-catalog`: a crash test takes the steps of two open transactions in turns and finds each wholly there or wholly gone after a crash (U-05).
- `urdr-server`: speaks protocol 1.2. Clients open a transaction with `Begin`, send queries (update queries too), stores, retrievals and deletes as its steps, and end it with `Commit` or `Rollback`. Steps run in the order they arrive. A transaction belongs to its connection and is rolled back when the connection closes. `ResultEnd` reports how many documents a query changed, and `Welcome` lists `XQUF30` (U-06).
- `urdr-engine`: `Transaction::delete_document_if` deletes only a document still at the expected version (U-06).
- `urdr-qt3-runner`: CI fetches the XQuery Update Test Suite and fails a pull request that drops the engine below 85% of its applicable tests (U-00, U-02).
- `urdr-qt3-runner`: run the XQuery Update Test Suite (`urdr-xquts`, `scripts/fetch-xquts.sh`), with states that share documents and reports per test group (U-00).
- `docs`: plan the XQuery Update and multi-step transactions track (U-00 to U-06).
- `urdr-engine`: restoring and deleting backups, and listing every backup, now need the `admin` role instead of `manage-users`, so a user manager cannot read a database by restoring its backup (security review finding M5, decision `database-backup`). Studio shows the restore and delete buttons to administrators only.
- `urdr-xslt`: serialize transformation results with their output
  definitions: `transform` returns serialization parameters for the
  principal result and each `xsl:result-document`, built from
  `xsl:output` declarations (named and unnamed, by import precedence),
  `xsl:character-map` and the attributes of `xsl:result-document`. The
  method defaults to `html` for an `html` root element, and `build-tree`
  decides whether a result becomes a document node; a map in a result
  tree is `SENR0001` (X-02).
- `urdr-qt3-runner`: the XSLT 3.0 runner grades serialization assertions
  with the transformation's own output settings (X-02).
- `urdr-xml-validate`: read RELAX NG schemas in compact syntax (`rng::load_compact`); all of James Clark's compact syntax tests pass, and TEI's `tei_all.rng` and `tei_all.rnc`, fetched at a pinned release, give the TEI fixture the same results (SA-11).
- `urdr-xml-validate`: validate documents against RELAX NG schemas in XML syntax, with the built-in and XML Schema datatype libraries, `include` and `externalRef` through a resolver, and errors with paths; every case of James Clark's test suite passes (SA-11).
- `urdr-xml-validate`: fetch James Clark's RELAX NG test suite (`spectest.xml`, `compacttest.xml`) at a pinned commit and run `spectest.xml` in a harness that reports per section (SA-00).
- `urdr-xml-validate`: ISO Schematron (`schematron::load`, `load_embedded` for rules inside RELAX NG such as TEI's, `validate`): patterns, rules, phases, variables, abstract patterns and rules, includes, diagnostics, properties and SVRL reports, with XPath through the schema XPath trait; 45 of the 50 cases of the Schematron conformance suite pass, and TEI's own rules run (SA-12).
- `urdr-xq-exec`: `validate:rng`, `validate:schematron` and their `-report` forms in `urn:urdr:validate` check documents against RELAX NG and Schematron schemas given as nodes (SA-13).
- `urdr-engine`: every document and binary resource has an opaque version, and stores and deletes may require
  the version they read, failing with the new `urdr:RES0004` if someone changed the document meanwhile
  (decision `conditional-store`). Ratatoskr 1.1 carries it as `expected_version`, `ResourceDone.version` and
  `ResourceEntry.version`; the HTTP API as `ETag`, `If-Match` and `If-None-Match: *`, answering `412`; the Rust
  and TypeScript clients as `store_document_if` / `expectedVersion`, `retrieve_document_versioned` /
  `retrieveDocumentVersioned` and `delete_document_if`; the shell as `\store DB PATH FILE VERSION` and
  `\delete DB PATH VERSION`, with versions shown by `\ls`. Stores now return the new version.
- `docs`: refresh the user guide against `main` at `1fb86af`: Studio,
  WebSocket origin and request log settings (`--studio`, `--allow-origin`,
  `--log-file` and their `urdr.toml` keys), `init --exists-ok`,
  `import --no-bulk`, `\ls`, `\indexes` and `\whoami`, the entry size
  limits, HTTP JSON options, parallel index builds, and the 22 Nov 2026
  QT3 and dictionary benchmark numbers.
- `urdr-studio`: saving a document tab checks the document's version on the
  server, so a save never overwrites changes stored or a delete made since
  the tab read it, even at the same instant (ST-08, decision
  `conditional-store`).
- `urdr-protocol`: protocol 1.1 adds `Validate` and `ValidationReport`, which
  check a text against its XML Schema without storing it, and the error
  code `urdr:SCHM0001` (ST-08, decision `validate-request`).
- `urdr-engine`: `Session::validate` finds the schema a text names through
  its location hints or `xml-model` instruction among stored documents and
  reports each issue with its constraint and node path (ST-08).
- `urdr-xml-validate`: validation error paths give each step's position
  among same-named siblings, such as `/letters[1]/letter[2]/@n` (ST-08).
- `urdr-server`: answers `Validate`, with the text in pieces like
  `StoreDocument` (ST-08).
- `urdr-client`: `Client::validate`, sent only to servers that speak 1.1
  (ST-08).
- `@urdr/client`: `Client.validate`, sent only to servers that speak 1.1
  (ST-08).
- `urdr-studio`: the XML editor checks a well-formed document against the
  schema it names and lists schema errors in Problems at their line; the
  state reads Valid when there are none (ST-08).
- `urdr-studio`: edit stored XML documents in document tabs of the workbench, opened
  from Browse's "Edit as XML", with well-formedness checked as you type,
  Format, and Save that asks first when someone else saved meanwhile (ST-08).
- `urdr-xml-validate`: read and check XSD 1.1 assertions (`xs:assert` and the `xs:assertion` facet) through `xsd::load_with_xpath` and the query engine's XPath (SA-09).
- `urdr-xq-exec`: add `SchemaXPath`, the query engine's implementation of the XPath-in-schemas trait, so validators can run XSD assertions, type alternatives and Schematron rules with full XPath (SA-09).
- `urdr-xml-validate`: read notation declarations (`xs:notation`) and check `xs:NOTATION` values and uses (SA-01).
- `urdr-xml-validate`: open content (`xs:openContent`, `xs:defaultOpenContent`) in reading and validation; W3C XSD suite at 97.2% of schema tests and 97.5% of instance tests (SA-01, SA-03).
- `urdr-xml-validate`: read `xs:redefine` and `xs:override`, with the constraints on redefinitions; W3C XSD suite at 96.7% of schema tests and 97.1% of instance tests (SA-01).
- `urdr-xq-analyze`: in-scope schema definitions from the host and from `import schema` (through `ModuleResolver::schema`), whose types, element and attribute declarations queries can now name (SA-05, first part).
- `urdr-xq-plan`, `urdr-xq-exec`: queries can cast to the simple types of imported schemas, call their constructor functions, test values and nodes against schema types with `instance of`, `element(N, T)`, `schema-element()` and `schema-attribute()`, and validate documents and elements with the `validate` expression (SA-06).
- `urdr-qt3-runner`: offers the `schemaImport`, `schemaValidation` and `typedData` features; XQuery modules import an environment's schema by its namespace (SA-07).
- `urdr-xml-validate`: read and check substitution groups, abstract elements, `block` and `final` on elements and complex types, and validate with `xsi:type`; W3C XSD suite at 95.8% of schema tests and 96.7% of instance tests (SA-01, SA-03).
- `urdr-xml-validate`: read XSD 1.1 type alternatives (`xs:alternative`), inheritable attributes and `xs:error`, and select an element's type by its type table when validating (SA-09).
- `urdr-xml-validate`: add the `xpath::XPathCompiler` trait that validators use to run XPath in schemas, for XSD assertions and Schematron (SA-09).
- `urdr-engine`: compacting a database writes the copy with a page cache
  of at most 128 MiB, as a backup does, instead of one as large as the
  database's own. With the default 1 GiB cache, compacting the 1 GB
  dictionary held 2.2 GB of pages; it now holds 1.15 GB (performance
  lane after P1-33).
- `urdr-txn`: a compaction or backup writes its copy's pages back in
  runs whenever half of the copy's cache holds unwritten pages, instead
  of one page at a time as the cache evicts them. With the smaller cache
  above, compacting the 1 GB dictionary takes 47 s instead of 53 s.
- `urdr-bufmgr`: dropping a page from the cache no longer searches every
  cached page for it: the clock looks just behind its hand first. That
  search took a third of the database thread's time while compacting
  the 1 GB dictionary; compaction now takes 52 s instead of 64 s, and
  the whole load 164 s instead of 179 s (performance lane after P1-33).
- `urdr-txn`: a transaction that writes a lot no longer keeps its whole
  write-ahead log in memory until it commits: a write, and each step of
  an abort, makes the log durable once more than two segments of it
  wait (32 MiB by default). Building the full-text index of the 1 GB
  dictionary held about 0.8 GB of log on top of the page cache
  (performance lane after P1-33).
- `urdr-fulltext`: a phrase decodes its smallest word's postings in
  full and each other word's only for the units the word before it has,
  skipping records without them and stepping over unwanted positions;
  `search_best_by` takes the caller's document order and reads the
  labels of only the `n` hits it returns, however many tie; and a unit's label
  is found without reading its whole document's units. In the 1 GB
  dictionary, phrase lookups take 45 ms at p99 instead of 59 ms, and
  `a i` 66 ms instead of 89 ms (performance lane after P1-33).
- `urdr-engine`: full-text hits for a query that needs only the best
  few are picked in document path order inside the index.
- `urdr-engine`: a top-N prefix lookup in ascending root, Czech, Slovak
  or English order, such as the first 50 lemmas starting with `str`,
  stops reading the value index once nothing later can be among the
  first 50. In the 1 GB dictionary, prefix lookups take 9 ms at p99
  instead of 68 ms (decision `prefix-early-stop`, performance lane
  after P1-33).
- `urdr-index`: the value index files the few values that sort before
  what their folded keys say (a combining letter such as `uͦ`, an
  isolated Arabic vowel mark, a `čh`) apart, under their own key byte,
  and adds `ValueIndex::starts_with_until`. The entry layout is version
  4; an index of an earlier layout is rebuilt when its database opens
  (60 s for the 1 GB dictionary).
- `urdr-collation`: `Collation::folded_bound` and `FoldedBound`, which
  bound where strings sort from their folded keys.
- `urdr-xq-exec`: `fn:collection` resolves a relative URI against the static base URI, raises `FODC0004` for one that cannot be resolved, and returns collections of any items through the new `AvailableDocuments::collection_items` (P1-05).
- `urdr-qt3-runner`: build test collections from queries (P1-05).
- `urdr-xq-functions`: the document `fn:json-to-xml` builds has the static base URI of the call as its base URI (P1-05).
- `urdr-qt3-runner`: the schema the catalog names only by the functions namespace, for the XML form of JSON, is loaded from the suite's `fn/json-to-xml/schema-for-json.xsd` (P1-05).
- `urdr-xdm`: maps of more than 32 entries are persistent tries, so `map:put` and `map:remove` on a large map that is still in use no longer copy the whole map (P1-05).
- `urdr-xml-serialize`: `doctype-system` and `standalone` with a result that is not one element raise `SEPM0004`, and unprefixed element names in a parameter document use its default namespace (P1-05).
- `urdr-xml-parse`: `xml:id` values are whitespace-collapsed (P1-05).
- `urdr-qt3-runner`: a result that cannot be serialized fails `serialization-matches` instead of stopping the check, so an `any-of` can still accept the serialization error (P1-05).
- `urdr-xq-exec`: a path step that mixes nodes and other items on the left of another `/` raises `XPTY0019` rather than `XPTY0018` (P1-05).
- `urdr-xq-functions`: the `$place` argument of `fn:format-dateTime`, `fn:format-date` and `fn:format-time` names timezones for a country code and moves a value to the local time of an IANA timezone, from a short built-in table of zones (P1-05).
- `urdr-xq-plan`: a library module given as the query raises `XPST0003` instead of `urdr:NIMP0001` (P1-05).
- `docs`: refresh the user guide against `main` at `9dc863b`: new pages
  on changing documents (update queries and transactions), monitoring
  (`--log-format`, `--log-level`, `--metrics-listen`) and upgrading
  (`urdr upgrade`, `serve --upgrade`), the transaction limits, what
  works today, and the 23 Nov 2026 QT3 and dictionary benchmark numbers.
- `urdr-xml-validate`: identity constraints (`xs:unique`, `xs:key`,
  `xs:keyref`), with selectors and fields in XSD 1.1's subset of XPath,
  read and checked when documents are validated, keyrefs against keys of
  the same element or of elements below it (SA-01, SA-03).
- `urdr-xml-validate`: Schematron messages with `role="nonfatal"`, as TEI marks its advice, no longer make a document invalid (SA-12, decision `schematron-validity`).
- `urdr-xml-validate`: check TEI's Schematron rules against golden SVRL reports from SchXslt on Saxon, with `scripts/tei-schematron-golden.sh` to regenerate them (SA-12).
- `urdr-studio`: the login screen's marbled ink now mixes continuously instead of breathing on a loop, a little faster than before, and a press or a drag stirs it through a small fluid simulation that spreads and settles naturally. It stays still with reduced motion and costs little: WebGL at reduced resolution, about 30 frames a second while only drifting. The water follows the clock rather than the frame rate, so a stir settles in the same time on a slow machine.

## 0.1.2

- `urdr-xslt`: run stylesheets on the shared query engine: `transform`
  turns a stylesheet into an XQuery module (templates and modes become
  functions) and evaluates it. Covers template rules with priorities and
  import precedence, modes and `on-no-match`, `apply-templates`,
  `call-template`, `next-match` and `apply-imports` (also from named
  templates), parameters including tunnel parameters, `for-each` and
  sorting, `for-each-group`, `xsl:key` and `key()`, attribute sets,
  `xsl:number`, `xsl:iterate`, `xsl:analyze-string`, `xsl:try`, maps,
  `xsl:result-document`, `document()`, `copy-of()` and the XSLT type error
  codes; `parse_source` applies `xsl:strip-space` and
  `xsl:preserve-space` while reading source documents (X-02).
- `urdr-qt3-runner`: the XSLT 3.0 runner runs transformations and grades
  their results, with a 30-second limit per test (X-02).
- `urdr-xq-plan`, `urdr-xq-exec`: names known only at run time resolve with the static context of the module whose code runs: untyped values compared with `xs:QName`s, `xs:QName#1`, computed `fn:format-number` format names. Each library module keeps its own decimal formats and base URI, `resolve-uri#1` works through a function item, and `function-lookup#2` and `static-base-uri#0` function items keep the context they were made in (P1-05).
- `urdr-xml-validate`: complex types derived from other types, through
  `xs:complexContent` and `xs:simpleContent` extensions and restrictions;
  a restriction must allow only what its base allows
  (`derivation-ok-restriction`, checked on the content models' automata)
  and an extension must be allowed (`cos-ct-extends`). The `block` of
  element declarations is read for that check, and particles with
  `maxOccurs="0"` are left out, as XSD 1.1 says (SA-01, SA-03).
- `urdr-studio`: finish the dashboard design for 0.1.2. Home names the
  roles you signed in with, how many collections each database has and when
  each recent query ran, in the design's two columns; the query history
  shows each run's item count, time and clock time; the guide list keeps its
  groups folded until you open one; menus, drop-downs, the search's results,
  the context popover and dialogs are drawn on the page's body, and their
  glass is blurred again in Chrome and Firefox (the build had dropped the
  unprefixed `backdrop-filter`); a press on the login screen's marbled half
  sends a ripple through the ink (ST-03).
- `urdr-studio`: style the Guides page again: an unclosed rule in 0.1.1 left
  its list, search box, page and "On this page" unstyled. The build now
  stops on a stylesheet that nests a rule or leaves a block open (ST-03).
- `urdr-server`: keep the newest 10,000 logins and requests of Ratatoskr sessions in memory: who, from where, what, how long and how it ended, never document data, credentials or variable values. `--log-file`, or `file` under `[log]`, also appends them to a file, one JSON object per line. The new `ReadServerLog` request lets administrators read them (spec/protocol §4d, decision `server-log`, ST-07).
- `urdr-client` and `@urdr/client`: read the server log with `read_server_log` and `readServerLog` (ST-07).
- Urðr Studio: the Logs page switches between Studio's own log and the server's for an administrator, and picks up new requests while it is open (ST-07).
- `urdr-server`: serve Urðr Studio on a connection the HTTP API has already
  answered, so a reload no longer gets `urdr:HTTP0003 no such route` after
  the browser asked for another path such as `/` or `/.well-known/…`
  (ST-05).
- `urdr-studio`: follow the design more closely. The title bar has a search
  (Ctrl+K or ⌘K) that finds commands, databases, collections, documents and
  guide pages; a right-click anywhere opens Studio's own menu, with Cut,
  Copy, Paste and Select all in fields and the editor; every page's sidebar
  has the same head, and keeps its own width; Explain and Run sit at the
  right of the editor's toolbar, with pickers of the same height (ST-03).
- `urdr-fulltext`: every posting carries its unit's number of words
  (layout version 3; older indexes are rebuilt when the database opens),
  so searches rank hits from the postings and read labels only for the
  hits they return. New `FullTextIndex::search_best` gives the best `n`
  with every hit tied with the last; the engine uses it to read only the
  hits a query can use. Phrase lookups in the 1 GB dictionary: 52 ms at
  p99 instead of 105 ms (decision `fulltext-unit-lengths`; performance
  lane after P1-33).
- `urdr-fulltext`: searches read each word's postings into flat lists
  instead of a list per unit, and match a phrase by walking its rarest
  word and seeking the others to the same unit. Phrase lookups in the
  1 GB dictionary take 105 ms at p99 instead of 264 ms (performance lane
  after P1-33).
- `urdr-engine`: a top-N lookup such as the 50 first lemmas of a prefix in
  Czech order reads only the first 50 hits it can order and the few it
  cannot (a value longer than the index keeps, a wrapper element's
  candidates). One such hit used to make it read and sort every hit's
  document (performance lane after P1-33).
- `urdr-xq-exec`: built-in functions cast untyped arguments to the declared atomic parameter type and reject non-string values for string parameters (`XPTY0004`); an untyped array index is cast to `xs:integer` (P1-05).
- `urdr-xq-exec`: a `try` does not catch errors raised while evaluating a global variable (P1-05).
- `urdr-xq-exec`: `count`, `subsequence` and general comparisons over a range `a to b` are worked out from its bounds, and `codepoints-to-string` reads its argument as a stream (P1-05).
- `urdr-xq-plan`: `string-length()` and `normalize-space()` take `fn:string(.)`; a function reference with an arity too large to represent is `FOAR0002` (P1-05).
- `urdr-xq-functions`: decimal `div` rounds its last digit half to even instead of truncating it (P1-05).
- `urdr-xq-functions`: `fn:format-integer` spells numbers in French and Italian, and the picture `一` writes Japanese kanji numerals (P1-05).
- `urdr-xdm`: `NodeHandle::namespace_nodes` gives an element's namespace nodes, made on demand; they keep their identity and document order across calls (P1-05).
- `urdr-xq-plan`, `urdr-xq-exec`: the XPath namespace axis (`namespace::*`, `namespace::p`) works, and `fn:generate-id` is stable for namespace nodes (P1-05).
- `urdr-xq-syntax`: the URI of a `Q{...}*` wildcard is whitespace-collapsed, like that of a `Q{...}name` (P1-05).
- `urdr-qt3-runner`: offers the `namespace-axis` feature (P1-05).
- `urdr-xml-validate`: default and fixed values on element and attribute
  declarations, checked when the schema is read and when documents are
  validated; defaulted attributes are added to the validated tree
  (SA-01, SA-03).


## 0.1.1

- `urdr-engine`: a lookup in a collection no longer lists every document
  of the collection first. Each database keeps its collection lists from
  query to query until the next commit, so exact lemma lookups in the
  1 GB dictionary take 0.9 ms at p99 instead of 9.4 ms (performance lane
  after P1-33).
- `urdr-xq-exec`: `DynamicContext::xpath1_compatibility` runs a query in XPath 1.0 compatibility mode: built-in function arguments, arithmetic and general comparisons follow the XPath 1.0 conversions (P1-05).
- `urdr-qt3-runner`: tests that need the `xpath-1.0-compatibility` feature run in that mode (P1-05).
- CI: pull requests that change only the TypeScript client, Urðr Studio or the Docker files skip the Rust build, lint and test jobs (decision `ci-split`).
- `clients/studio`: Studio draws its own controls: drop-downs, menus and popovers on frosted glass that close on a click outside or Escape, and thin scrollbars. A right-click on a database, collection, document, query tab or history entry lists what can be done with it (Delete asks in Studio's own dialog), with "Open browser menu" last; Shift+right-click opens the browser's menu. The explorer, the editor and the preview resize by dragging, and keep their size (ST-03, ST-04).
- `clients/studio`: Guides, the last item of the rail, shows the user guide inside Studio: the pages in the order and groups of the guide's README, search, an outline of the page, and an "Open in a new query" button on example queries (shell examples keep the context their session set). Home links to the guides. The Docker image's Studio stage now copies `docs/guide` (ST-03).
- `docs/guide`: a new page, "Using Studio", and the page list grouped into Querying and Running a server.
- `clients/studio`: Studio opens on a Home screen, which the logo leads back to: a greeting with the server's version and address, New query and Browse data, the databases you can read with Browse and Query for each, recent queries with Clear history, and a hint on querying a whole collection (ST-03).
- `clients/studio`: Logs, a new page in the rail, lists every request Studio sent to the server since the page opened: when, what, on what, how long it took, and how it ended (items returned, or the error code and message). Show only failed requests, download the log as text, clear it, or open a logged query again. Home's Activity card shows the latest requests (ST-03).
- `clients/studio`: Explain shows the plan as a tree of steps coloured by what they do (read documents, use an index, filter, build the result), each folding what is under it, with the legend pinned under the plan; "Show as text" shows the server's text (ST-03).
- `urdr-fulltext`: a full-text build decodes documents and finds their units on
  its helper threads too, through the shared build pipeline
  (`urdr_index::pipeline`), so the database's thread only reads each
  document as stored and merges the results (decision `parallel-builds`).
  `FullTextBuild::add` takes a `BuildDoc` (performance lane after P1-33).
- `urdr-collation`: `alternate=blanked` ignores spaces and punctuation at every level, and numeric UCA collations report that they cannot match parts of strings, so `fn:contains` and its relatives raise `FOCH0004` with them (P1-05).
- `urdr-qt3-runner`: offers the `infoset-dtd`, `simple-uca-fallback`, `advanced-uca-fallback`, `non_unicode_codepoint_collation` and `non_empty_sequence_collection` features; an environment collection with `uri=""` is the default collection (P1-05).
- `urdr-xq-syntax`: queries can be parsed as XQuery 1.0 and 3.0 or XPath 2.0 and 3.0 (`Version::V1_0`, `Version::V3_0`): later syntax is a syntax error and reserved function names follow the version (P1-05).
- `urdr-xq-analyze`: built-in functions and arities follow the language version, and XQuery 1.0's prolog rules apply in 1.0 (variables in scope only after their declaration, `XQST0054` for circular variables, `XQST0093` for circular modules, `XPST0051` for casts to non-atomic types) (P1-05).
- `urdr-xq-exec`: `DynamicContext::version` applies the pre-3.1 argument rules of `fn:error`, `fn:string-join` and `fn:format-number`, and XQuery 1.0's `xs:QName` cast rules (P1-05).
- `urdr-qt3-runner`: tests written only for earlier language versions run in that version within the XQuery and XPath 3.1 reports; `--exact-spec` restores the old counting (P1-05).
- `clients/studio`: query tabs are named from their query (for example "count book in books") until renamed by double-click; each tab keeps its last results and its last plan until it is closed; the history and the messages can be cleared; several JSON items are copied and downloaded as one JSON array, so the file is valid JSON (ST-03).
- `clients/studio`: Studio no longer saves passwords in the browser's local storage, where they were plain text, and deletes any that 0.1.0 saved. The browser's password manager can remember them instead (ST-03).
- `clients/studio`: the login shows the name instead of the logo, a new tagline and the languages it speaks; "Server label" says what the optional name is; every saved server has one of six colours, shown in the saved list, the title bar and the status line; the saved list shows the three most recent with "Show more". The title bar puts Urðr and the address on the left and the user on the right, the logo no longer disconnects, selected text, rows and tree nodes are clearly visible, and the document table's header sits flush (ST-03).
- `urdr-xml-serialize`: the direct XML-to-JSON mapping of decision `xml-to-json`. With the new `json-nodes` parameter set to `direct`, the JSON method writes elements and documents as plain JSON objects (`{"entry": {"@num": "1", "lemma": "dům"}}`), with repeated elements as arrays and mixed content as `#text` and `#content`, instead of a string of their XML. `json-arrays` names elements that are always arrays (P1-07).
- `urdr-engine`, `urdr-server`, `urdr-http-api`: JSON results, in Studio, the shell, the clients and `POST /v1/query`, now give elements and documents as plain JSON. Ask for the old string of XML with `?json=w3c`, the request parameter `Q{urn:urdr:serialization}json-nodes` set to `w3c`, or by setting `json-node-output-method`; `?arrays=` and `json-arrays` make chosen elements always arrays (P1-07).
- `docs`: decision `entry-size-limit`: one B+tree entry stays limited to
  about 1 KB, and every index cuts its entries to fit, instead of storage
  taking larger entries on overflow pages.
- `urdr-index`: rebuild the value index on several threads (decision
  `parallel-builds`). Helper threads decode each document, find its nodes'
  paths in a copy of the path summary (`PathIndex::table`, `PathTable`) and
  compute its entries, which go to the sort in document order a fixed number
  of documents later; the sort sorts each buffer on several threads. The disk
  sees the same operations whatever the number of threads.
  `ValueRebuild::add` takes a `BuildDoc` (a decoded document, or one as
  stored with its name table), and `urdr_index::pipeline::Pipeline` offers
  the scheme to other builds (performance lane after P1-33).
- CI: the release button asks which parts to build and publish (Docker image with Studio, Studio zip, binaries, npm package) instead of offering fixed `image` and `full` modes; macOS and Windows run only when the binaries are asked for (`docs/releasing.md`).
- `docs`: the user guide's examples use a made-up `library` database instead of real dictionary data, and `maintaining.md` makes that a rule for every page.
- `urdr-xslt`: read XSLT 3.0 stylesheets: modules with `use-when`, static
  parameters and variables, shadow attributes, includes and imports with
  precedence, forwards- and backwards-compatible modes, and static errors
  with W3C codes for every element, attribute, expression, pattern and
  attribute value template (X-01, decision `xslt-shared-engine`).
- `urdr-qt3-runner`: the `urdr-xslt30` runner compiles each test's
  stylesheet with `urdr-xslt` and passes tests that expect static errors
  (X-01).
- `urdr-xq-syntax`: `parse_expr_in` and `parse_sequence_type_in` parse a
  range of a larger text, so spans point into it (X-01).
- `urdr-xml-parse`: `Parser::position` gives the byte offset reached (X-01).
- `urdr-xslt`: check stylesheets across declarations: duplicate variables,
  templates, functions and character maps; calls to undeclared templates
  and parameters; undeclared or circular attribute sets and character
  maps; conflicting `xsl:mode`, `xsl:output` and `xsl:decimal-format`
  declarations; declared modes in packages; `xsl:break` and
  `xsl:next-iteration` placement; reserved namespaces; and the lexical
  form of names, modes and fixed attribute values (X-01).
- `urdr-qt3-runner`: run the W3C XSLT 3.0 test suite: `scripts/fetch-xslt30.sh`, a
  catalog reader, grading and reports, and the `urdr-xslt30` binary (X-00). See
  `docs/testing/xslt30.md`.
- `urdr-nodestore`: read a document's chunks as stored with
  `NodeStore::read_encoded`, and decompress and decode them on any thread
  with `EncodedDocument::decode`, given the names from
  `NodeStore::name_table`, so index builds can decode documents on several
  threads (decision `parallel-builds`; performance lane after P1-33).
- `urdr-index`: storing a document no longer fails with "record of … bytes
  exceeds the limit of 987" (`urdr:STOR0001`) when it holds several long
  values that start the same, or very deep nodes: value and path index
  lists now close before an entry would pass the B+tree's limit.
  Performance lane after P1-33.
- `urdr-xq-plan`: `check_static_types` applies the optional static typing feature to a plan: it infers static types and raises `XPTY0004` and `XPST0005` pessimistically. (P1-05)
- `urdr-qt3-runner`: tests that need the `staticTyping` feature run with it, and tests that need it absent run without it. (P1-05)
- `urdr-xml-parse`: `ParseOptions::xml11` reads documents that declare XML 1.1 by the 1.1 rules: NEL and LS line ends, character references to C0 controls, restricted characters, namespace undeclarations. All 266 XML 1.1 tests of the W3C XML conformance suite pass. (P1-05)
- `urdr-xq-syntax`, `urdr-xq-analyze`: `ParseOptions::xml11` and `StaticContext::xml11` apply the XML 1.1 rules to query text (line ends, C0 character references) and allow namespace undeclarations in direct constructors. (P1-05)
- `urdr-xq-exec`, `urdr-xq-functions`: `DynamicContext::xml11` lets `fn:codepoints-to-string` produce C0 controls and `fn:parse-xml` read XML 1.1 documents. (P1-05)
- `urdr-qt3-runner`: tests that need XML 1.1 run with it. (P1-05)


## 0.1.0

- `urdr-xml-validate`: wildcards (`xs:any`, `xs:anyAttribute`) with
  `namespace`, `notNamespace`, `notQName` and `processContents`, read and
  validated; an element particle takes precedence over a wildcard, as in
  XSD 1.1 (SA-01, SA-03).
- `urdr-fulltext`: build full-text indexes on several threads (decision
  `parallel-builds`). The database's thread reads each stored document while
  helper threads cut earlier ones into words and group them by term; it
  merges their results in document order, a fixed number of documents
  later, so the index and every disk operation are the same whatever the
  number of threads. `FullTextBuild::add` now takes the document as an
  `Arc<StoredDocument>`, and `FullTextBuild::threads` sets how many threads
  a build uses (by default as many as the machine runs at once, up to 8).
  On the 100 MB dictionary benchmark the full-text step of a load drops
  from about 7.7 s to 5.5 s on 4 cores (performance lane after P1-33).
- CI: start a release from the Actions tab: run **Release** on `main` with `release` set to `image` or `full` and a version, and it tags the tested commit (`image-vVERSION` or `vVERSION`) once every check has passed, then publishes (`docs/releasing.md`).
- `clients/studio`: Admin › Indexes lists each collection's value index state
  and full-text indexes, declares and drops full-text indexes, and defers and
  builds value indexes, showing each action only to users who may take it;
  tall dialogs scroll instead of running off the screen (ST-06).
- `urdr-protocol`: `ListIndexes` lists each collection's value index state and
  full-text indexes with their definitions, answered by `IndexList` frames
  (decision `list-indexes`, ST-06).
- `urdr-engine`: `Session::indexes` and `FullTextSpec::from_def` (ST-06).
- `urdr-server`: serve `ListIndexes` (ST-06).
- `urdr-client`: `Client::list_indexes`; the shell lists indexes with
  `\indexes DB [COLLECTION]` (ST-06).
- `@urdr/client`: `listIndexes(database, collection?)` (ST-06).
- `urdr-xq-exec`: `declare copy-namespaces no-inherit` is honoured; an
  element built in an enclosed expression sees the namespace declarations
  of enclosing direct constructors; a nested element does not inherit the
  bindings namespace fixup made for its parent; a namespace node that
  conflicts with the element's name renames it or raises `XQDY0102`;
  `xml:id` values are whitespace-collapsed (P1-05).
- `urdr-xq-plan`: element constructors carry the namespace declarations of
  their enclosing direct constructors (P1-05).
- `urdr-xml-parse`: `TreeBuilder::rename_open` renames the element just
  opened (P1-05).
- `urdr-xml-validate`: named model groups (`xs:group`), attribute groups
  (`xs:attributeGroup`, circular references taken as a union, as XSD 1.1
  says) and `defaultAttributes` on `xs:schema` (SA-01).
- `urdr-storage-mem`: in-memory `StorageBackend` and the shared backend conformance suite (`conformance` feature, `backend_conformance_tests!`), reused by the page store.
- `urdr-sim`: deterministic simulation harness with a seeded single-threaded async executor, simulated clock, fault-injecting simulated disk (lost, torn and reordered writes, sync errors, full disk), deterministic sync primitives, and a seed runner that replays failures (P0-04).
- `urdr-xdm`: XDM core types (P0-07): items, immutable shared sequences, atomic values with all XPath 3.1 built-in atomic types, unbounded `Integer` and `Decimal`, date/time and duration values, node handles over a `TreeSource` trait, insertion-ordered maps with `op:same-key` keys, arrays, and a function item placeholder.
- `urdr-storage-api`: on-disk format version 1 (8 KiB pages, 32-byte page header with CRC-32C checksum, page ID and LSN; file header with feature flags) and the async `StorageBackend` trait. See `docs/storage/format.md`.
- Ratatoskr wire protocol 1.0 draft (P0-19): frame format, session, auth, query, result, cancel and error messages as a Protocol Buffers schema in `spec/protocol`, shared test vectors, a generated Rust codec in `urdr-protocol` and a generated TypeScript codec in `@urdr/client`.
- Workspace scaffold: layered crates, layer check, CI, architecture and agent guides, Phase 0 work packages.
- Changelog fragments: pull requests add `changelog.d/<branch>.md` instead of editing `CHANGELOG.md`; `cargo xtask changelog-check` runs in CI and `cargo xtask changelog-release` assembles a release section.
- CI: run pull requests, `main` and nightly jobs on Linux only; macOS and Windows tests move to a new release workflow (`v*` tags or manual). Clippy cross-checks the Windows and macOS targets on Linux, fuzzing moves from every pull request to a nightly workflow, superseded pull request runs are cancelled, and documentation-only changes skip build and test jobs.
- `docs`: user guide: install from source in Getting started, a new
  walkthrough "Your first database" with checked examples, and a page
  "What works today" listing which features each tool reaches.
- `urdr-io`: I/O completion port backend `IocpFs` for Windows, with overlapped requests that own their buffers until completion and the shared I/O test suite (P0-15, part 3).
- `urdr-io`: io_uring backend `UringFs` for Linux, with owned buffers held until completion, short-transfer resubmission and the shared I/O test suite (P0-15, part 2).
- `urdr-wal`: write-ahead log with checksummed, self-locating records in preallocated segments, group commit, checkpoints, segment truncation and recovery that discards a torn tail but stops on mid-log damage (P0-16, part 1). See `docs/storage/wal.md`.
- `urdr-wal`: crash simulation suite on the simulated disk: no acknowledged commit is lost across 10,000 seeded crash runs, also with failing syncs; pull requests run 1,000 seeds and a nightly workflow runs 10,000 per platform (P0-16, part 2).
- `urdr-storage-page`: the page map survives any crash: with a write-ahead log attached, every allocate and free is logged, map pages are logged as full images before they are written, and `PageStore::open_with_wal` replays the log; new WAL record kinds `PAGE_ALLOC` and `PAGE_FREE`; crash suite on the simulated disk, 10,000 seeds nightly (P0-17, part 2).
- `urdr-storage-page`: B+tree node page format: slotted pages with fence keys, the keys' shared prefix stored once, four-byte key heads for fast search, compaction and splitting with suffix-truncated separators (P0-17, part 3). See `docs/storage/page-store.md`.
- CI: the nightly storage crash simulation runs on Linux only; the release workflow runs the 10,000-seed sweeps on macOS and Windows, matching the Linux-only policy for pull requests, main and nightly.
- `urdr-storage-page`: `PageStore`, the on-disk storage backend: one data file of checksummed 8 KiB pages, a two-bit page map per 32,576-page group, lowest-free-first allocation and stepped file growth; passes the backend conformance suite on the simulated and real disk (P0-17, part 1). See `docs/storage/page-store.md`.
- `urdr-bench`: add a buffer manager hit-path benchmark (optimistic read,
  shared and exclusive fix, and a miss for scale), run nightly (P0-18).
- `urdr-bufmgr`: add the buffer manager: one memory slot per page ID
  (vmcache), clock eviction, optimistic reads with locked writes, and
  write-back only after the log is durable up to the page's LSN (P0-18).
- `urdr-bufmgr`: add a B+tree on the buffer manager: optimistic walks that
  restart on change, splits up to the root, freeing of empty leaves, and
  WAL logging with full page images and crash recovery (P0-18b).
- `urdr-bufmgr`: add page pins and `try_fix_exclusive`, so a change can
  latch several pages without waiting while it holds a latch (P0-18b).
- `urdr-io`: `Fs` and `File` traits with owned 4096-aligned buffers, the portable thread-pool backend with direct I/O, durable flush per platform and poisoning after a failed flush, and the shared I/O test suite (`testsuite` feature) (P0-15, part 1). See `docs/storage/io.md`.
- `urdr-collation`: the `fold` collation, `urn:urdr:collation:fold`, matches text ignoring accents and case, exactly as the value index's folded keys do (P1-34 b, decision `fold-collation`).
- `urdr-xq-exec`: comparisons, `order by`, `group by`, `declare default collation` and the collation-aware built-ins (`compare`, `sort`, `distinct-values`, `index-of`, `min`, `max`, `contains`, `starts-with`, `ends-with`) use the query's collations instead of only the codepoint collation (P1-34 b).
- `urdr-xq-plan`: `=` and `starts-with` lookups under the fold collation use the value index's folded keys; `EXPLAIN` shows `folded equal to` and `folded starting with` (P1-34 b).
- `urdr-engine`: queries search whole collections with `fn:collection`, `fn:uri-collection`, `fn:doc` and `fn:doc-available`, named database first (`collection("dictdb/dict")`); lookups that start there use the path and value indexes and read only the documents with hits (P1-34, decisions `collection-uris` and `collection-reads`).
- `urdr-xq-plan`: index scans start at `fn:collection` and `fn:doc` too, and carry a value-index lookup for `=`, `eq` and `starts-with` predicates, also for the context document; `EXPLAIN` shows both (P1-34).
- `urdr-compare`: run the W3C QT3 suite on BaseX 13.0 and eXist-db 6.4.1 through Urdr's QT3 runner and grader (`urdr-compare-qt3`, `scripts/qt3-references.sh`), weekly in the `Comparison` workflow, and chart each engine's pass rate per area next to Urdr's (decision `qt3-references`).
- `urdr-compare`: add MySQL 8.4 as a relational speed reference: the dictionary is parsed into entry and folded lemma tables and bulk-loaded, and load time, size and the `exact`, `prefix` and `fetch` lookups are timed and charted as "MySQL (relational reference)" (P1-33, decision `mysql-baseline`).
- `scripts/chartbook.sh`: the QT3 "pass rate by area" chart no longer reports 0% for an area with no applicable tests, such as Serialization under XP31, whose test sets are XQuery-only (P1-04).
- `urdr-shell`: without `--format`, queries keep their own `declare option
  output:method` (`auto`); `\format` also takes `auto`, `html` and `xhtml`
  (decision `output-precedence`).
- `urdr-xml-serialize`: tests for `canonical` against the Canonical XML 1.1
  examples (P1-04).
- `spec/protocol`: a request's output method and parameters take precedence over the query prolog's output declarations, and an unspecified method keeps the query's declared one (decision `output-precedence`).
- `urdr-xml-serialize`: Serialization 3.1 in full: the `xhtml`, `html`,
  `text` and `adaptive` methods next to `xml` and `json`, every
  serialization parameter (indentation, encodings, CDATA sections,
  doctypes, character maps, Unicode normalization, ...), parameter
  documents, and encoded output with `serialize_to_bytes` (P1-04).
- `urdr-xq-functions`: `fn:serialize` with an options map or an
  `output:serialization-parameters` element (P1-04).
- `urdr-engine`: result items follow the query's `declare option
  output:...` declarations; an output method or parameter the request
  sets explicitly wins, and `QueryRequest::output_method` is now an
  `Option` (decision `output-precedence`).
- `urdr-qt3-runner`: serialization assertions use the parameters the test
  query declares, including parameter documents.
- `clients/typescript`: a query without an `output` option leaves the
  method unspecified, so the query's own declaration applies.
- `urdr-difftest`: the `urdr-difftest` tool runs dictionary and TEI query lists on Urdr, BaseX and eXist-db and reports every answer where Urdr differs, with `scripts/difftest-refs.sh` to set up the reference processors (P1-32).
- `urdr-bench`: seeded dictionary and TEI corpus generators shaped like the Haller and Sermo fixtures, with made-up words, 1 MB to 1 GB, and the `urdr-datagen` command to generate corpora and check their ratios (P1-30).
- `spec/protocol`: the `BackupDatabase`, `ListBackups`, `RestoreDatabase` and `DeleteBackup` requests (§4c, decision `database-backup`), with test vectors. The server refuses them until the rest of P1-27 lands.
- `urdr-server`: back up a database into the data directory's `backups/` folder, list backups, restore one under a new name and delete one (spec/protocol §4c, decision `database-backup`, P1-27). `urdr-engine` has the same as `Session::backup_database`, `list_backups`, `restore_database` and `delete_backup` after `Engine::with_backups`; `urdr-txn` adds `Database::backup_into`, the compaction copy without the swap. The TypeScript client has `backupDatabase`, `listBackups`, `restoreDatabase` and `deleteBackup`.
- `urdr-engine`: binary resources (`Session::store_binary`, `Session::retrieve`) and listing of databases, collections and their contents, filtered by read access (P1-20, for P1-23).
- `urdr-client`: flush each frame after writing it, so a large request no longer stalls when TLS keeps its end buffered. Windows, with its small socket buffers, waited 30 s for an answer to storing a 260 KB document.
- `@urdr/client`: connect over TLS 1.3 with SCRAM-SHA-256-PLUS login, run and stream queries with JSON or XML results and cancel, manage databases, collections and documents, and report server errors as `UrdrError` with W3C codes (P1-24, slice 1).
- CI: the TypeScript job builds `urdr` and runs the client's live tests against it; `tests/slice1/` holds the slice 1 scenario, which passes up to the restart step.
- `urdr serve` reads its settings from `urdr.toml` in the data directory, or the file given with `--config`; command-line flags win (P1-22, decision 72).
- `urdr-server`: the config-file test uses a path that is absolute on Windows too, so the Windows release tests pass.
- `urdr-server`: the protocol and WebSocket tests flush their TLS writes, like the client since the flush fix, so large frames reach the server on Windows too.
- Repository: `.gitattributes` checks text files out with LF line ends on every platform, so the full-text golden files match on Windows.
- `urdr-server`: after ending a connection, the server reads what the client still sends for up to 2 s before closing, so a client sending an oversized message gets the `urdr:PROT0004` error instead of a reset connection, as happened on Windows.
- `urdr-difftest`: open the engine with an administrator-only access control, after the engine started checking permissions (P1-21).
- `urdr-engine`: first engine API (unstable): sessions, databases, collections and documents with exact round trip and well-formedness checks, kept in memory until the catalog and node store land; queries run on the evaluator with a stored document as context item, each result item serialized on its own (P1-20, slice 1).
- `spec/protocol`: `Execute.explain` asks the server for a query's plan, as one `xs:string` item, instead of running it (P1-22, decision 58).
- `urdr-engine`, `urdr-server`: `Session::explain` and `Execute.explain` return the plan a query would run with, including the indexes of its context document's collection, without running it (P1-22, decision 58).
- `urdr-shell`: `\explain QUERY` prints the plan; `urdr-client` has `Client::explain` and `Query::explain`, and the TypeScript client `explain()` (P1-25, P1-24).
- `urdr-protocol`: fuzz target `frame_decoder` for the Ratatoskr frame decoder, run 10 minutes nightly; it checks that decoding never panics and that re-encoding is stable (P1-22).
- `urdr-http-api`, `urdr-server`: the HTTP API under `/v1` on the server's TLS port: databases, collections, XML documents, binary resources and queries, answered in JSON or XML by `Accept`; HTTP Basic login or one-hour tokens, which end with a new password; at most 4 password checks at once and a growing wait after 5 failed logins from one address; cross-site requests and non-JSON queries refused; timeouts for slow clients; described in `docs/http-api.openapi.json` (P1-23, decision 75). Work package P1-07 plans a direct XML-to-JSON mapping (decision `xml-to-json`).
- Docs: new decisions are one file each in `docs/decisions/`, named by slug, so parallel pull requests no longer claim the same decision number (decision `decision-files`).
- `urdr import`, `\import` in the shell, `Client::import` and `Session::import`: bulk import of a file or folder tree, with sub-folders as sub-collections, through a running server with the user's permissions (P1-20, decision 65).
- `spec/protocol`: error codes `urdr:LIMT0001` (query memory limit) and `urdr:LIMT0002` (result-size limit) (P1-20).
- `urdr-client`: a load test holds 1,000 idle logged-in connections while 50 others stream query results, and checks that every connection is still served (P1-22).
- Workspace: the minimum supported Rust version is now 1.88 (was 1.85), so dependency security fixes can be used (decision 31).
- `urdr-security`: SCRAM-SHA-256 and SCRAM-SHA-256-PLUS login with `tls-exporter` channel binding, and the built-in `admin` user created from `URDR_ADMIN_PASSWORD` or a generated password (P1-21, slice 1).
- `urdr-server`: release builds of `urdr` for Linux (static, musl), macOS and Windows, and a Docker image on GHCR tested with the slice 1 scenario; a `v*` tag makes a draft GitHub release with them (P1-26, decision 73).
- `@urdr/client`: ready for npm, with repository metadata, public access and a build before packing; the release attaches the package for publishing by hand (P1-26).
- `urdr-engine`, `urdr-server`: queries run under a memory limit (`urdr:LIMT0001`) and a result-size limit (`urdr:LIMT0002`), set with `urdr serve --max-query-memory` (1 GiB) and `--max-result-size` (256 MiB) (P1-20).
- `spec/protocol`: resource messages for creating and dropping databases and collections and for storing, retrieving and deleting documents, with the `urdr:RES0001`-`RES0003`, `DOC0001`, `PERM0001` and `NIMP0001` error codes (P1-22, slice 1).
- `urdr-protocol`, `@urdr/client`: encode and decode the new resource messages; shared test vectors cover each one.
- `spec/protocol`: `Execute.context_database` and `context_path` name the stored document a query starts from (decision 32).
- `urdr-security`: users, roles and grants with read, write and manage on databases and collections, saved crash-safely in `security/access.json` (P1-21, decisions 46 and 47).
- `urdr-engine`: every operation is checked against the caller's grants and refused with `urdr:PERM0001`; sessions can manage users, roles and grants, and whoever creates a database gets `manage` on it (P1-21, decision 49).
- `urdr-server`: loads users and grants from the data directory, and refuses to start if other accounts can read or change the security files (P1-21). Data directories made by earlier builds may need `chmod go-rwx` on `security/`.
- `spec/protocol`: privileges `FILES`, `NETWORK` and `PROCESSES` for the query sandbox: a query reaches files, hosts and programs only with the grant and only those the server opens (P1-21, decision 59).
- `urdr-security`: the query sandbox. Grants `files`, `network` and `processes`, and `Sandbox`, which checks a file, host or program against them and the server's allow-lists; everything is closed by default and the server's own files never open (P1-21, decision 59).
- `urdr-server`: `urdr serve --allow-folder`, `--allow-host` and `--allow-program`; the engine gets `Engine::with_sandbox` and `Session::sandbox_file`, `sandbox_host` and `sandbox_program` (P1-21).
- `urdr-client`, `urdr-shell`: the Rust and TypeScript clients and the shell know the `files`, `network` and `processes` grants (P1-24, P1-25).
- `urdr-server`: the `urdr` binary with `init` and `serve`: TLS 1.3 listener, Ratatoskr handshake, SCRAM-SHA-256(-PLUS) login, queries with streamed result chunks and cancel, and database, collection and document requests with documents sent in pieces (P1-22, slice 1).
- CI: the macOS and Windows clippy cross-check skips `urdr-server`, whose TLS library needs the target's C headers; release builds test it natively.
- `urdr-client`: new Rust client for Ratatoskr: TLS 1.3, SCRAM-SHA-256-PLUS login, queries, databases, collections, documents in pieces, and users, roles and grants (P1-25, decision 53).
- `urdr-shell`: `urdr shell` with history, completion, multi-line queries ended by `;`, backslash commands, indented XML and JSON, and one-shot mode for scripts (`-c`, `-f`, standard input) (P1-25, decisions 54 and 55).
- `urdr-engine`: keep databases on disk, one directory each, with collections and documents in the catalog and node store; every request is one transaction, and data survives restarts (P1-20).
- `urdr-server`: `urdr serve` stores databases under `<data-dir>/databases`; storage failures answer the new `urdr:STOR0001` (P1-22).
- `urdr-xq-exec`: `Interrupt` stops a running query from outside, checked at every node an axis step visits (P1-03).
- `urdr-engine`: enforce a query's `timeout_ms` with `urdr:TIME0001`, and let `CancelToken` stop a query mid-evaluation; no limit unless the client sets one (decision 41, P1-20).
- TypeScript client: `connectWebSocket` connects over WebSocket, and a browser entry point (the `browser` export condition, or `@urdr/client/browser`) loads no Node.js module (P1-24).
- `spec/protocol`: frame types 64–76 to create and drop users and roles, set credentials, grant and revoke, and list users and roles; new passwords travel as SCRAM credentials, never as text (P1-21, decisions 48 and 50). `urdr-protocol` and `@urdr/client` gain the codecs and test vectors.
- `urdr-server`: handle the user-management messages (create and drop users and roles, set credentials, grant, revoke, list users and roles), so clients can manage access over the network (P1-21).
- `@urdr/client`: `createUser`, `setPassword`, `createRole`, `addRole`, `grant`, `revoke`, `listUsers`, `listRoles` and the rest; new passwords are turned into SCRAM credentials in the client (P1-24, decision 50).
- `urdr-security`: `ScramCredential::from_parts` builds a credential a client derived, refusing weak parameters (P1-21).
- `spec/protocol`: say that new passwords are prepared as at login (UTF-8 bytes, no SASLprep yet) and that salts may be at most 1024 bytes.
- `urdr-xq-plan`, `urdr-xq-exec`: global variable declarations (`declare variable $x external`, with optional type and default, and `declare variable $x := expr`), variable references and SequenceType checks of their values (P1-03).
- `urdr-engine`: bind a request's external variables (strings, numbers, booleans, typed atomic values, XML and JSON) to the query; XPath queries use them without a prolog (P1-20, P1-22).
- `urdr-security`: `scram::verify_password` checks a clear-text password against a stored SCRAM credential, for HTTP Basic authentication (P1-23, decision 75).
- `spec/protocol`: WebSocket on the same TLS port, chosen by ALPN; `GET /ratatoskr` with subprotocol `ratatoskr.v1`, one binary message per frame (P1-22, decision 60).
- `urdr-server`: browsers can connect over WebSocket on the Ratatoskr port (`wss://HOST:7878/ratatoskr`, subprotocol `ratatoskr.v1`), chosen by ALPN in the TLS handshake (P1-22, decision 60).
- `urdr-io`: open database files on Windows without `FILE_FLAG_WRITE_THROUGH`, so a page write no longer waits for the disk; `sync_data` at commit still makes changes durable, as on Linux and macOS.
- CI: an `image-v*` tag makes an image-only release, which tests on Linux and pushes only the Docker image to GHCR, without macOS or Windows runners or a GitHub release (`docs/releasing.md`).
- `urdr-xsd-types`: XML Schema 1.1 built-in atomic types (P0-08). Lexical parsing with whitespace handling and facets, canonical output with XPath's rules for `xs:double` and `xs:float`, the full casting table, and value comparisons with implicit timezones. All 5,081 QT3 cast and comparison tests the test evaluator can run pass. See `docs/query/xsd-types.md`.
- `urdr-xq-syntax`: recursive-descent parser for XQuery 3.1 and XPath 3.1 (P0-10) with a typed AST, source spans and grammar-level static errors (`XPST0003`, `XQST0031`, `XQST0087`, `XQST0090`, `XQST0118`), and a canonical printer; every applicable QT3 query parses or fails with an expected error, and parse-print-parse round-trips. New `xq_parser` fuzz target.
- `urdr-xq-analyze`: static analysis (P0-10b). Builds the static context from the host, the prolog and imported library modules, resolves every name in the AST in place, and raises the static errors of XQuery 3.1 and XPath 3.1 that need no static typing (`XPST0008`, `XPST0017`, `XPST0081`, `XPST0051`, `XQST0045` and about 50 more). Every applicable QT3 test that expects only static errors fails with an expected code, and no other test gets a static error. See `docs/query/static-analysis.md`.
- `urdr-xq-functions`: signature table of the 197 built-in functions of Functions and Operators 3.1, tagged by language version.
- `urdr-xq-syntax`: a `namespace-node()` step without an axis selects namespace nodes in XPath and raises `XQST0134` in XQuery.
- `urdr-xsd-regex`: the XPath regular-expression dialect (P0-11). Parses XML Schema 1.1 regexes with the XPath additions, applies the flags `s`, `m`, `i`, `x` and `q` with their XPath meaning, and runs patterns on the linear-time `regex` crate, or on `fancy-regex` with a step limit for back-references and multi-line `^`. Implements the regex parts of `fn:matches`, `fn:replace` and `fn:tokenize` with the codes `FORX0001` to `FORX0004`. All 1,292 QT3 regex cases the test evaluator can run pass. See `docs/query/regex.md`.
- `urdr-xml-parse`: streaming XML 1.0 parser (P0-12). Checks well-formedness and Namespaces in XML 1.0 on top of `quick-xml`, decodes UTF-8, UTF-16, ISO-8859-1 and the WHATWG encodings, reads the internal DTD subset for entities and attribute defaults, and expands entities. Reports entity references, CDATA sections and the DOCTYPE so documents can be written back as authored (decision D16). External entities load only through an explicit resolver; entity bombs, deep nesting and huge tags hit configurable limits. Passes all 1,974 applicable tests of the W3C XML conformance suite. See `docs/xml/parser.md`.
- `ARCHITECTURE.md`: invariant 21 now also keeps entity references, CDATA sections and the document type declaration (decision D16).
- `scripts/fetch-xmlconf.sh` fetches the W3C XML conformance suite; `scripts/fetch-testdata.sh` calls it. New fuzz target `xml_parser`, run in the nightly workflow.
- `urdr-xq-syntax`: context-sensitive XPath/XQuery lexer (P0-09) with parser-driven modes, source spans, comments kept as trivia, and a stand-alone `tokenize` driver; every applicable QT3 query tokenizes. New `fuzz/` crate with a lexer fuzz target, run for 10 minutes in CI.
- `clients/studio`: admin screens: the user's own account and password; users, roles and grants; backups (back up, list, restore, delete); and database compaction from the browser. Each shows only the actions the user may take (ST-06).
- `clients/typescript`: export the `BackupInfo` type (ST-06).
- `clients/studio`: a database browser, with a tree of databases and collections, document listings and previews, uploads, downloads, new databases and collections, deletes, and queries opened on a collection or document. It shows only the actions the logged-in user may take (ST-04).
- `urdr-server`: answer `ListDatabases` and `ListCollection` with what the user may read, split over frames under the client's frame limit; `list_databases` and `list_collection` in the Rust client, `listDatabases` and `listCollection` in the TypeScript client, and `\ls` in the shell (decision `listing-requests`, ST-02).
- `spec/protocol`: add `ShowPrivileges`, answered with `Privileges` frames, so any user can read their own roles and every grant that applies to them (decision `own-privileges`, ST-04). The server answers it, the Rust client has `privileges()`, the TypeScript client `showPrivileges()`, and the shell `\whoami`.
- `urdr-server`: refuse WebSocket upgrades from web pages of other origins with `403`, unless listed with `--allow-origin` or `origins` under `[websocket]` (decision `websocket-origin`, ST-05).
- `urdr-server`: serve Urðr Studio under `/studio/` from the folder named with `--studio` or `dir` under `[studio]` (decision `studio-serving`, ST-05).
- `urdr-server`: `urdr init --exists-ok` succeeds without changes when the data directory is already set up, and an empty `URDR_ADMIN_PASSWORD` counts as unset (ST-05).
- Docker: the image includes Urðr Studio and serves it, `docker-compose.yml` runs it on this machine only, releases attach `urdr-studio-VERSION.zip`, and `docs/studio/running.md` explains opening it to a network (ST-05).
- `ci`: build Urðr Studio and run its end-to-end tests in the TypeScript client job, which now also runs when `clients/studio/` changes (ST-03).
- `clients/studio`: add Urðr Studio, a React web app on the TypeScript client, with the connect screen and the query workbench: query tabs, CodeMirror with XQuery highlighting, Run and Explain, context, output and timeout pickers, streamed results with Load all and Cancel, errors marked at their span, history, light and dark themes, and the new logo (ST-03).
- `spec/protocol`: add `ListDatabases` and `ListCollection` requests, answered with `ResourceList` frames, so clients can list the databases and collections a user may read (decision `listing-requests`, ST-01). The server answers them with `urdr:NIMP0001` until ST-02 lands.
- `docs`: add the Urðr Studio track (`docs/work-packages/studio.md`), its design language (`docs/studio/design.md`) and decisions `studio-client` and `studio-design`.
- `urdr-compare`: Urdr now runs the path lookup across the whole dictionary with `fn:collection`, and fetches entries with `fn:doc` instead of a context document (P1-33, P1-34).
- `urdr-compare`: Urdr now runs the accent- and case-insensitive exact and prefix lemma lookups with the `fold` collation; all three databases compare a lemma's whole value with the same folding (P1-33, P1-34).
- `urdr-compare`: new tool that compares Urdr's load time, size on disk and lookup latency with BaseX and eXist-db on the dictionary workload, over each server's network interface and with matching indexes; `scripts/compare.sh` starts all three, and the weekly `compare.yml` workflow archives the results and charts them (P1-33, decision `database-comparison`). Lookups across the whole dictionary run in BaseX and eXist-db only until Urdr has `fn:collection`.
- `urdr-security`, `urdr-engine`: a user with `manage-users` may only hand
  out grants they hold, and roles whose every grant they hold; only
  administrators give the `admin` role. Changing another user's password
  or dropping them needs every privilege that user has. Before,
  `manage-users` could give itself `admin` or the sandbox's `files`,
  `network` and `processes` (decision 76, security baseline finding H2).
- `urdr-xq-syntax`: count each descent through the operator levels as
  four units of the nesting limit, so the deepest query the parser accepts
  fits a 2 MiB stack in release builds. Before, about 200 nested
  parentheses overflowed the stack and aborted the process (security
  baseline finding H1).
- `urdr-server`: run on threads with a 16 MiB stack
  (`QUERY_THREAD_STACK`), so deeply nested queries also fit in debug
  builds and the evaluator has headroom.
- CI: the nightly benchmark job and the QT3 job on `main` also send their results to the maintainer's chart notebook (`scripts/chartbook.sh`). Sending is skipped without the `CHARTBOOK_TOKEN` secret and never fails CI. The `bench-results` branch and the CI artifacts stay the record (P0-06, P0-02).
- `urdr-qt3-runner`: `Processor` trait, spec and dependency filtering, result grading, JSON and HTML reports per test set, the `urdr-qt3` binary with a stub processor, and a CI job that uploads the report (P0-02).
- `urdr-qt3-runner`: secret-seeded 10% holdout split with `--select all|visible|holdout`; holdout reports carry counts only, and CI publishes visible results and holdout totals separately (P0-03).
- `urdr-crashtest`: crash-injection harness that re-runs the test binary as a child, kills it by timer or at seeded crash points, restarts it and checks a user invariant; works on Linux, macOS and Windows (P0-05).
- `urdr-bench`: seeded XMark-shaped document generator (`urdr-xmark`), a parse-only criterion baseline, and a nightly workflow that archives results per commit on the `bench-results` branch (P0-06).
- `urdr-sim`: `SimFs` and `SimFile` implement `urdr_io::Fs` and `File` on the simulated disk and pass the shared `urdr-io` test suite. The simulated disk now models directory durability (create, rename and remove survive a crash only after `sync_dir`), queues `set_len` like a write, and can make the next sync fail on purpose (`fail_next_sync`, `fail_next_sync_of`). `SimHandle::block_on` now accepts futures that borrow from the caller (P0-15).
- `urdr-qt3-runner`: QT3 catalog reader and `scripts/fetch-testdata.sh`, pinned to qt3tests commit `201a6e4` (428 test sets, 31,821 test cases); CI fetches the suite and requires it (P0-01).
- `docs`: user guide in `docs/guide/`: configuration reference, indexes,
  full-text options, compaction, security and limits, and how Urdr is
  measured, refreshed daily (decision `user-guide`).
- `urdr-compare`: `scripts/compare.sh` gives eXist-db a 3 GB container with the same 1.5 GB heap as BaseX, so it no longer dies mid-run, and prints how eXist-db stopped (exit code, killed for memory, end of its log) if it does.
- `urdr-compare`: the Comparison workflow now builds the `urdr-compare` binary; `--bin urdr` had filtered it out, so the Compare step stopped with "missing urdr-compare".
- CI: after each merge to `main`, the test job sends the XSD test suite totals to the maintainer's chart notebook (`xsd-pass-rate`, `xsd-passed`). Skipped without the `CHARTBOOK_TOKEN` secret and never fails CI (SA-00).
- `urdr-bench`: `urdr-dictbench` records the peak resident memory of the run (`peak_resident_mb`), and `scripts/chartbook.sh dictionary` sends it as `dict-peak-memory`, with the load split into import and compaction as `dict-load-parts` (P0-06).
- `urdr-xml-validate`: the XSD test suite harness also writes `totals.json` to `URDR_XSDTESTS_REPORT`, and `scripts/chartbook.sh xsd` sends its pass rate and passed count as `xsd-pass-rate` and `xsd-passed` (SA-00).
- CI: a merge to `main` cancels the older, still-running `main` CI run, as pull requests already did.
- CI: a cancelled run no longer reports a red `Test (ubuntu-latest)` check.
- CI: build the tests once and run them in two halves on two runners.
- CI: artifacts are kept for 7 days (QT3 reports from `main`) or 1 day (everything else).
- CI: time limits on every job, a 5-minute limit per test, and a memory cap on the QT3 run, so a runaway query or a hung test fails the job instead of stalling it and its cancellation.
- CI: artifacts expire sooner (7 days for pull request QT3 reports and benchmark files, 90 for QT3 reports from `main`), and only `main` saves the Rust build cache.
- CI: run the tests on one runner again; the two-runner split measured slower (6.5 vs 5 minutes).
- CI: run the pull request tests with cargo-nextest, which runs every crate's tests side by side, and build tests with line-table debug info only, cutting the test job from about 7 minutes to about 3.
- `urdr-server`: the `urdr` program uses the mimalloc memory allocator
  (decision `memory-allocator`). The 100 MB dictionary benchmark loads in
  about 18 s instead of 25 s, and its lookups are 10 to 35% faster at the
  99th percentile; peak memory during the load is about 14% higher.
- `urdr-fulltext`: reading the text of a full-text index's units takes
  about half the time: each element's name is looked up once in the skip,
  inline and choice lists instead of compared with every entry, and the
  `xml:lang` of a document's elements is looked up once per document
  instead of once per unit. Building the index over the 100 MB dictionary
  benchmark takes about 11.8 s instead of 13.8 s.
- `urdr-catalog`: a bulk import can defer a collection's value index
  (decision `bulk-import`, the one exception to invariant 9 in
  `ARCHITECTURE.md`). `Catalog::defer_value_index` marks it: documents
  are then stored without value entries and lookups in the collection
  use the path index. `Catalog::build_value_indexes` builds every
  deferred index from its documents in one step, and `Catalog::open`
  builds what a crash left deferred. `CollectionInfo` reports it with
  `values_deferred` and `has_value_index`. `urdr-txn`: `Rebuild::finish`
  holds transactions off until the rebuild is dropped.
- `urdr-txn`: `VTree::rebuild` replaces everything in a versioned tree by
  records pushed in key order, written page by page and swapped in under
  the tree's root in one logged step, with transactions held off
  meanwhile (decision `bulk-import`). `urdr-bufmgr` adds `BTree::pages`
  and `BTree::replace_with` for it. The first step of the bulk import
  mode.
- `urdr-nodestore`: decoding a stored document allocates less: short
  ORDPATH labels are kept inline, labels are rebuilt in one reused
  buffer, and linking nodes no longer copies parent labels. Reading a
  100 MB dictionary's 15,000-node file drops from about 5.4 ms to
  3.7 ms, which every query that reads whole documents gains.
- `urdr-bufmgr`: a checkpoint writes neighbouring dirty pages together, up
  to 32 in one write (`StorageBackend::write_pages`), with up to 8 writes in
  flight, instead of one page at a time. At 100 MB in `urdr-compare`, the
  compaction after an import drops from about 5 to 2.2 s and the value
  index build from about 9.5 to 7 s.
- `urdr-storage-page`: only one change of the data file's length is in
  flight at a time. Two writes that grew the file at once could have
  their `set_len` calls land out of order, and the shorter one cut off
  pages the other had just written.
- `urdr-index`: make a document's value entries in one pass over its
  records instead of finding every node and reading its string value, and
  look up each name's path once per parent path. Building the value index
  of the 100 MB dictionary takes 9.1 s instead of 10.4 s, and storing it
  with the index kept 36.4 s instead of 39.9 s.
- `urdr-collation`: fold Latin text (Latin-1, Latin Extended, General
  Punctuation) character by character from a table made once with the
  full rules, skipping ICU4X; the folded keys do not change. Building the
  value index of the 100 MB dictionary takes 10.4 s instead of 12.0 s.
- `urdr-fulltext`, `urdr-catalog`: a full-text index built over documents
  already stored, such as one declared on a full collection, is written
  in one pass straight into packed shared records (`FullTextIndex::build`,
  decision `fulltext-shared-records`) instead of records per document and
  term, so the build writes far fewer records and the next compaction has
  nothing to pack.
- `urdr-fulltext`: build full-text indexes with less work per word. Words go
  straight from the text into the build's term lists, with no token, string
  or per-document map made for each word; plain Latin text is cut into words
  by a fast path that gives the same words as the full Unicode rules; the
  build's maps use a faster hash. On the 100 MB dictionary benchmark the
  full-text step of a load drops from about 8.1 s to 7.2 s (performance lane
  after P1-33).
- `urdr-engine`, `urdr-client`, `urdr-shell`: imports of 16 MB of XML or
  more store their documents without value index entries and build the
  index in one step at the end (decision `bulk-import`); `urdr import
  --no-bulk` keeps it on, and `\reindex DB COLLECTION` builds what an
  import cut short left off. A database idle for five minutes builds it
  too.
- `urdr-protocol`: `DeferValueIndex` and `BuildValueIndexes` requests
  (frames 83 and 84), also in the TypeScript client.
- `urdr-nodestore`: reading part of a document (decision `partial-reads`)
  no longer builds a label for each record it leaves out, and label
  lengths are worked out from each code's first byte instead of decoding
  its value. On the 100 MB dictionary benchmark, fetching one entry from
  a named document and the prefix lookup are about 10 to 15% faster at
  the 99th percentile.
- `urdr-bufmgr`: compaction and backup copies build each tree page by page
  from keys in order with the new `btree::BulkLoad`, without logging, and
  checkpoint before the copy is used (decision `unlogged-copies`). The
  100 MB dictionary import with its compaction went from 52.7 s to 44.3 s,
  and the data on disk from 2.37 to 2.21 times the XML.
- `urdr-client`: turn off Nagle's algorithm on the connection, as the
  server already does, so the last piece of a request no longer waits for
  the server's delayed acknowledgement. Storing the 100 MB dictionary
  with the index deferred drops from 20 s to 10 s. The TypeScript client
  does the same under Node.
- `urdr-nodestore`: a partial read stops decoding a chunk once nothing
  after the current record in it is needed. At 100 MB in `urdr-compare`,
  prefix p99 drops from about 32 to 25 ms.
- `urdr-engine`: an index lookup over `fn:collection` or `fn:doc` reads
  only the found nodes' subtrees and ancestors, not their whole
  documents, when the query provably looks only inside them (decision
  `partial-reads`). At 100 MB, `path` lookups drop from about 10 to
  4.5 ms at p99 and `fetch` from 9.7 to 4.0 ms.
- `urdr-fulltext`: a search builds the label and reads the length of only
  the units it matched, not of every unit in each document with a match.
  Phrases of very common words, which match in hundreds of documents, are
  found in half the time: over the 100 MB dictionary benchmark, the search
  for "u a" takes about 29 ms instead of 61 ms, and the whole phrase
  lookup about 143 ms instead of 175 ms.
- `urdr-client`: imports keep two documents in flight, so the next one is
  sent and parsed while the server stores the last. `urdr-engine`: a
  document is parsed on the caller's thread before its job reaches the
  database thread, with `Catalog::store_events` (`urdr-catalog`) storing
  the parsed events. Storing the 100 MB dictionary with the value index
  deferred takes 6.0 s instead of 9.7 s.
- `urdr-xq-functions`: `fn:matches`, `fn:replace`, `fn:tokenize` and
  `fn:analyze-string` reuse the last 64 patterns each thread compiled
  instead of compiling the pattern again for every call. A phrase lookup
  that cleans each text node with `replace(., '[^\p{L}\p{N}]+', ' ')`
  spent over 90% of its time compiling that pattern.
- `urdr-bufmgr`: a B+tree scan copies entries out of a leaf only up to its
  end key and in growing batches, and `VTree::range` keeps the copies
  instead of copying each key and value twice more. At 100 MB in
  `urdr-compare`, prefix lookups with many hits are about 10% faster and
  exact and fetch medians about 12% faster.
- `urdr-nodestore`: a partial read steps over the records it does not
  keep instead of building and dropping them. At 100 MB in the
  comparison, the top-50 prefix lookup drops from about 83 to 30 ms at
  p99 and `path` lookups from 4.1 to 2.7 ms.
- `urdr-index`, `urdr-engine`: `ValueIndex::eq_each` and
  `starts_with_each` hand value index hits over one at a time, with their
  values borrowed, and a top-N lookup in ascending order keeps its first
  hits as they come, copying only their values. Lookups also no longer
  copy the folded value out of each key or collect each entry's nodes.
- `urdr-engine`: a top-N lookup keeps the first N hits as it goes
  through them, mostly with one collation comparison per hit, and
  `ValueIndex::eq_valued` and `starts_with_valued` no longer sort hits
  nobody needs sorted. At 100 MB in `urdr-compare`, prefix lookups with
  12,000 to 26,000 hits are about 25% faster and others about 15%.
- `urdr-engine`: a query that wants the first few full-text hits passing
  a filter, `(ft:search(...)[P])[position() le N]`, reads only the
  documents of the best few hits first, and every hit only if too few of
  those pass (decision `best-hits-first`). Answers do not change. Over
  the 100 MB dictionary benchmark the phrase lookup for "u a" takes about
  34 ms instead of 134 ms, and the phrase p99 is about 33 ms.
- `urdr-xq-exec`: `[position() le N]` and `[position() lt N]` stop
  pulling their input after the `N`-th item, as `[N]` already did; items
  after it are not evaluated. Hosts learn through
  `IndexResults::fulltext_ran_out` when a query used every full-text hit
  they gave.
- `urdr-engine`, `urdr-index`: a query that sorts an index lookup's hits
  by their own value and keeps the first N, such as the comparison's
  "first 50 lemmas starting with a prefix in Czech order", now sorts the
  hits by the values the value index holds and reads only those N. At
  100 MB its p99 drops from 3.3 s to about 80 ms. New
  `ValueIndex::eq_valued` and `starts_with_valued` return each hit's
  whole value where the index holds it.
- `urdr-engine`: a query that calls functions it declares itself still
  reads only the parts of documents its index lookups found, when every
  declared function's body only steps down too (decision
  `partial-reads`). Before, any call of a declared function made it read
  whole documents.
- `urdr-index`: `ValueIndex::rebuild` builds the value index again from
  the documents: entries are sorted, in run files next to the database
  when they outgrow 64 MiB, then written page by page and swapped in
  (decision `bulk-import`). `finish_keeping` keeps the entries of
  documents that were not rebuilt. The catalog uses it when the fold or
  the entry layout changes: 14.5 s instead of 33 s for 100 MB of
  dictionary XML. `urdr-txn` adds `Database::fs`.
- `urdr-engine`, `urdr-server`: each database now caches up to 1 GiB of
  pages by default instead of 128 MiB, set with `[storage] cache` in
  `urdr.toml` or `--cache-size` (decision `page-cache-size`). Loading the
  100 MB comparison dictionary drops from 92 s to about 56 s.
- `urdr-xq-plan`: add the path index hook: `use_path_index` turns paths
  from the document node into index scans with a walking fallback, and
  `EXPLAIN` shows them (P1-02).
- `urdr-xq-exec`: run index scans from host-supplied `IndexResults`,
  falling back to walking the document (P1-02).
- `urdr-engine`: read path index entries with the context document before
  a query runs, and use them for every path that fits (P1-02, P1-14).
- `urdr-xq-plan`: `use_range_indexes` answers filters that compare a declared range index's keys with a literal or an external variable from a `RangeScan`, only where the result is exactly that of walking the document (decision 56); `range_scans` lists them and `EXPLAIN` shows them (P1-02, P1-14c).
- `urdr-xq-exec`: evaluate `RangeScan`s from the host's index results, and `evaluate_atomized` for index keys (P1-02).
- `urdr-engine`: key expressions of declared indexes run on the XQuery evaluator (decision 51); `Session::create_index` and `drop_index`; queries read range indexes with the context document; new error `urdr:INDX0001` (P1-14c).
- `urdr-index`: `KeyEvaluator::evaluate` takes the document as `&Arc<StoredDocument>`, so an evaluator can hand out its nodes (P1-14c).
- `urdr-xml-serialize`: add `write_events`, which writes parser events back
  as the markup the author wrote (entity references, CDATA, DOCTYPE), for
  returning stored documents (P1-04, slice 1).
- `urdr-xml-parse`: add an immutable in-memory XDM tree built from parser
  events, implementing `TreeSource` (P1-01, slice 1).
- `urdr-xml-serialize`: add the `xml` and `json` output methods and a
  Canonical XML 1.1 writer; JSON writes attributes as their value (P1-04,
  slice 1).
- `urdr-xq-plan`: lower analyzed queries to logical plans for paths,
  predicates and comparisons, merge `//` steps, and print `EXPLAIN` text
  (P1-02, slice 1).
- `urdr-xq-exec`: evaluate plans as lazy pull-based iterators on any
  `TreeSource`, with every axis but `namespace` (P1-03, slice 1).
- `urdr-engine`: building deferred value indexes (`BuildValueIndexes`,
  `Session::build_value_indexes`, `\reindex`) now needs `manage` on the
  database, as compaction does, since every write to the database waits
  while it runs; `write` on one collection could stall the whole database
  before. Imports by users without it keep the index entry by entry
  (engine) or leave the build to the server's idle build (client, shell).
- `urdr-xq-functions`: `fn:format-date`, `fn:format-time`,
  `fn:format-dateTime` with English, Czech and German names (decision
  `format-date-languages`), `fn:format-integer`, and `fn:parse-ietf-date`
  (P1-05 c).
- `urdr-server`: the `timezone` setting (`--timezone`), a fixed offset such
  as `+01:00` that queries take as their implicit timezone; UTC by default
  (decision `implicit-timezone`).
- `urdr-http-api`: a query may ask for its own implicit timezone with
  `"timezone"`.
- `urdr-engine`: `Engine::with_implicit_timezone`,
  `QueryRequest::implicit_timezone` and `parse_timezone`.
- `urdr-xq-functions`: arithmetic on dates, times and durations, the date and
  duration component functions, timezone adjustment, `fn:dateTime` and the
  current date and time (P1-05 c).
- `urdr-xq-exec`: `DynamicContext::current_datetime`, fixed for a whole query;
  UTC stays the implicit timezone (decision `implicit-timezone`).
- `urdr-xq-plan`, `urdr-xq-exec`: casts and constructor functions for the list types `xs:NMTOKENS`, `xs:IDREFS` and `xs:ENTITIES`, also as function items and through `fn:function-lookup` (P1-05).
- `urdr-xq-exec`, `urdr-xq-functions`: an untyped value converted to `xs:QName` or `xs:NOTATION` raises `XPTY0117` (P1-05).
- `urdr-xq-functions`: `fn:min` and `fn:max` reject a lone value of an unordered type and keep `xs:anyURI` when every value is one; `fn:sum` rejects `xs:duration` (`FORG0006`) (P1-05).
- `urdr-qt3-runner`: answer the `xsd-version` dependency with XML Schema 1.1, which the casting rules follow (P1-05).
- `urdr-xq-plan`: hosts can define collations under their own URIs with
  `LowerOptions::collations`, each mapped to a URI Urdr knows; the plan
  carries them to the evaluator (P1-05).
- `urdr-collation`: `Collation::with_uri` gives a collation another name
  (P1-05).
- `urdr-qt3-runner`: the suite's `caseblind` collation is the UCA at
  secondary strength (P1-05).
- `urdr-xq-functions`: the parameter and return types of every built-in function, generated from the Functions and Operators 3.1 function catalog (`types::types`) (P1-05).
- `urdr-xq-plan`: `ItemTest::Function` keeps its parameter and result types; `parse_seq_type` and `is_subtype` implement the subtype relation of XPath 3.1, section 2.5.6 (P1-05).
- `urdr-xq-exec`: `instance of function(T) as R` compares signatures, for declared, inline, built-in and partially applied functions, maps and arrays; function items passed where a function type is declared are coerced; a `filter` predicate's result is converted to `xs:boolean` (P1-05).
- `urdr-xml-parse`: attribute events and in-memory trees keep the identifier type the DTD declares (`Attribute::declared`, `AttributeType`); `xml:id` is always an ID.
- `urdr-xdm`: `TreeSource::is_id` and `is_idrefs`, false unless a source keeps attribute types.
- `urdr-xq-functions`: add `fn:id`, `fn:element-with-id` and `fn:idref` (P1-05).
- `urdr-xq-exec`: `fn:json-doc` reads the resource's bytes through the new
  `AvailableDocuments::resource_bytes` and detects UTF-16 and UTF-32 as RFC
  7159 says; bytes that are not valid in that encoding raise `FOUT1200`.
  `fn:unparsed-text` and its siblings raise `FOUT1190` for an unknown
  encoding and `XPTY0004` for an encoding argument that is not one string.
  `fn:error` raises `XPTY0004` (`XPTY0117` for `xs:untypedAtomic`) for a
  code that is not an `xs:QName` (P1-05).
- `urdr-xq-functions`: `fn:resolve-uri` raises `FORG0002` for an invalid
  URI and for a relative base URI; `fn:string` raises `FOTY0013` for a
  function item (P1-05).
- `urdr-xq-plan`, `urdr-xq-exec`: kind tests with a built-in type (`element(a, xs:integer)`, `attribute(*, xs:date?)`), `document-node(element(...))`, `xs:numeric` in sequence types, casts and its constructor, and string constructors (P1-05).
- `urdr-xq-exec`: computed element and attribute names may be EQName strings, `Q{uri}local` (P1-05).
- `urdr-qt3-runner`: `assert-eq` compares a single node result by its typed value (P1-05).
- `urdr-xq-exec`: add `fn:load-xquery-module`, which loads library modules from the host's `DynamicContext::modules` (a `ModuleSource`); function items remember the program they belong to (P1-05).
- `urdr-xq-plan`: library modules' decimal formats are lowered with the main module's; module and import prefixes are statically known namespaces (P1-05).
- `urdr-qt3-runner`: offer a test's modules to `fn:load-xquery-module`, and read namespaces declared on a `param` element (P1-05).
- `urdr-xq-functions`: add `fn:analyze-string`, `fn:parse-xml` and `fn:parse-xml-fragment`; the parser never loads external entities (P1-05).
- `urdr-xq-exec`: add `fn:random-number-generator`, deterministic for a seed (P1-05).
- `urdr-xsd-regex`: `Regex::parent_group` tells which group a capturing group sits in.
- `urdr-xq-analyze`: `analyze_program` returns the analyzed library modules with the main module (P1-05).
- `urdr-xq-plan`: lower imported library modules (`LowerOptions::libraries`), `declare context item`, annotated variable declarations, and casts to `xs:QName` of values known only at run time (P1-05).
- `urdr-xq-exec`: run `declare context item`; a global variable that depends on itself through a function call raises `XQDY0054`; `$s[3]` no longer drops an error raised before the third item (P1-05).
- `urdr-qt3-runner`: pass a test's library modules to the planner; a single-item result is the context item of an `assert` check.
- `urdr-qt3-runner`: an `assert` passes on the effective boolean value of its expression, as the QT3 catalog defines it, in Urdr's runner and in the BaseX and eXist-db grader; `unicode-version` dependencies are met only by the Unicode version of Urdr's character data (P1-05).
- `urdr-xq-plan`: `//T[p]` stays a child step when `p` calls
  `fn:position` or `fn:last`; `group by` keys name the last binding of
  their variable, and a declared key type applies to the atomized key
  (P1-05).
- `urdr-xq-exec`: `for ... allowing empty` checks the declared type
  against the empty sequence, and `DynamicContext::default_language` sets
  `fn:default-language` (P1-05).
- `urdr-xq-syntax`: a `processing-instruction("...")` test normalizes the
  string's spaces and raises `XPTY0004` if it is not an NCName;
  `declare base-uri` collapses whitespace (P1-05).
- `urdr-qt3-runner`: an environment namespace with an empty prefix sets the
  default element namespace, and a `default-language` dependency sets the
  default language (P1-05).
- `urdr-collation`: find one string in another under any collation, including UCA (`Collation::contains`, `starts_with`, `ends_with`, `find`), and normalize text to NFC, NFD, NFKC, NFKD or FULLY-NORMALIZED (P1-05).
- `urdr-xq-functions`: add `fn:normalize-unicode` and `fn:collation-key`; `fn:contains`, `fn:starts-with`, `fn:ends-with`, `fn:substring-before`, `fn:substring-after` and `fn:deep-equal` take every collation; relative collation URIs resolve against the static base URI (P1-05).
- `urdr-xq-plan`: `lower_with` and `LowerOptions`, so a host can set the default collation of an XPath expression (P1-05).
- `urdr-xq-plan`, `urdr-xq-exec`: the XSD 1.1 type `xs:error`, in sequence types, casts and as the function `xs:error#1` (P1-05).
- `urdr-xq-exec`: `castable as` raises errors from evaluating its operand instead of answering `false` (P1-05).
- `urdr-xq-functions`: add `fn:innermost`, `fn:outermost`, `fn:path`, `fn:generate-id`, `fn:lang`, `fn:contains-token`, `fn:trace`, `fn:default-collation`, `fn:default-language`, `fn:static-base-uri`, `fn:environment-variable` and `fn:available-environment-variables` (P1-05). Queries see no environment variables unless the host exposes them.
- `urdr-compare`: Urdr answers the `phrase` lookup with `ft:search` over a full-text index on `lemma` and `example`, declared after the load, and a test checks that `EXPLAIN` shows the index for every phrase the workload picks (FT-03).
- `urdr-xq-plan`, `urdr-xq-exec`, `urdr-xml-parse`: direct and computed node constructors, with content rules, node copying, namespace fixup and the `boundary-space` and `copy-namespaces` declarations (P1-03).
- `urdr-xq-exec`, `urdr-xq-plan`: evaluate local variables, FLWOR expressions (without window clauses), `if`, `some`/`every`, arithmetic, unary minus, `to`, `||`, `union`/`intersect`/`except`, node comparisons, `!`, `instance of`, `treat as`, `cast as`, `castable as`, `switch`, `typeswitch` and `try`/`catch`; global variables are computed once per query and may refer forwards (P1-03).
- `urdr-xq-functions`: numeric arithmetic operators with unbounded integers and decimals (P1-05).
- `urdr-xq-analyze`: resolve `prefix:*` name tests to their namespace URI.
- `urdr-xq-exec`, `urdr-xq-plan`, `urdr-xq-functions`: `fn:error` with any QName as its code and `$err:value`; `xs:QName` casts of literals resolve prefixes; `prefix-from-QName`, `local-name-from-QName`, `namespace-uri-from-QName`, `in-scope-prefixes`, `namespace-uri-for-prefix` and `resolve-QName` (P1-03, P1-05).
- `urdr-xq-functions`, `urdr-xq-exec`, `urdr-xq-plan`: `fn:format-number` with declared and host-supplied decimal formats; `lower_in` takes the static context's namespaces; the QT3 runner passes environment decimal formats and namespaces (P1-03, P1-05).
- `urdr-xq-plan`, `urdr-engine`: `ft:search` over the unit paths of a declared full-text index, from `collection(...)` or `doc(...)`, is answered by the index and reads only the documents with hits; `use_fulltext_indexes` makes it a `FullTextScan` that `EXPLAIN` shows, `IndexResults::fulltext` hands over the hits and scores, and `Session::create_fulltext_index` and `drop_fulltext_index` declare and drop indexes (FT-03).
- `urdr-server`: protocol messages `CreateFullTextIndex` and `DropFullTextIndex` let clients declare and drop full-text indexes; the Rust and TypeScript clients send them (`create_fulltext_index`, `createFullTextIndex`), and a TypeScript scenario suite checks hits and snippets against a live server (FT-03).
  `ft:snippet` makes runs of whitespace one space, and a full-text unit path may no longer hold an attribute step.
- `urdr-xq-exec`, `urdr-xq-functions`, `urdr-fulltext`: full-text search from queries with `ft:search`, `ft:score` and `ft:snippet` in namespace `urn:urdr:ft` (predeclared prefix `ft`) and a search-box query syntax of words, phrases, prefixes, `AND`, `OR`, `NOT` and parentheses, with `urdr:FTQY0001` for an invalid query; nodes are searched directly by `FullTextHandle::search_units`, which ranks exactly as the index does (FT-03, decision `fulltext-functions`).
- `urdr-xq-plan`, `urdr-xq-exec`: declared functions (with recursion limited by `DynamicContext::max_call_depth`, `urdr:LIMT0002`), inline functions that close over local variables, named function references, dynamic calls of functions, maps and arrays, and the higher-order built-ins `for-each`, `filter`, `fold-left`, `fold-right`, `for-each-pair`, `sort`, `apply`, `function-lookup`, `function-name` and `function-arity` (P1-03, P1-05).
- `urdr-xq-functions`: `fn:QName`.
- `urdr-xq-exec`: `order by` and `fn:sort` report keys that cannot all be compared as `XPTY0004` instead of panicking.
- `urdr-xq-plan`, `urdr-xq-exec`: function items for constructor functions (`xs:int#1`) and for focus functions (`name#0`, `last#0`), by reference and through `fn:function-lookup` (P1-03).
- `urdr-xq-functions`, `urdr-xq-plan`, `urdr-xq-exec`: call built-in functions: boolean, sequence, aggregate, string, regular-expression, numeric, `math` and node-name functions, `fn:deep-equal`, `fn:position` and `fn:last`, constructor functions such as `xs:integer(...)`, and the arrow operator with a static function name (P1-05).
- `urdr-xq-functions`, `urdr-xq-exec`: `fn:json-to-xml` and `fn:xml-to-json`; the QT3 runner ignores whitespace around an `assert-xml` fragment (P1-03, P1-05).
- `urdr-xq-plan`, `urdr-xq-exec`, `urdr-xq-functions`: map and array constructors, `?` lookups, and the `map:` and `array:` functions (P1-03, P1-05).
- `urdr-xq-functions`, `urdr-xq-exec`: `fn:parse-json` with all its options, including a `fallback` function (P1-03, P1-05).
- `urdr-xq-plan`, `urdr-xq-exec`: partial function application with `?` placeholders in static, dynamic and arrow calls (P1-03).
- `urdr-qt3-runner`: run the QT3 suite on the Urdr query engine instead of the stub processor, with result comparisons done independently of the engine; baseline XQ31 7.4%, XP31 6.0% (P1-03).
- `urdr-qt3-runner`: read `assert-xml` expected results as text, not re-escaped markup.
- `scripts`: send the QT3 pass rate per area of the suite (language, functions, operators, serialization, applications) to the chart notebook (P1-03).
- `urdr-xq-exec`: collected values count against the query's memory limit, and `count`, `exists`, `empty`, `head` and `subsequence` stream their input, so a query over a huge sequence no longer exhausts memory.
- `urdr-qt3-runner`: each test may hold 256 MB, the whole run has a 15-minute budget (`--budget`), and slow cases are named on stderr outside holdout runs.
- `urdr-xq-exec`, `urdr-xq-plan`, `urdr-xq-functions`, `urdr-xml-parse`: text resources (`fn:unparsed-text`, `unparsed-text-lines`, `unparsed-text-available`, `json-doc`) through a new `AvailableDocuments::unparsed_text` hook, the static base URI (`lower_with_base`, `declare base-uri`, `static-base-uri`, `resolve-uri`), `fn:base-uri`, `document-uri`, `nilled`, `encode-for-uri`, `iri-to-uri` and `escape-html-uri`; RFC 3986 URI resolution in `urdr_xml_parse::uri`; the QT3 runner serves environment documents, collections and resources (P1-03, P1-05).
- `urdr-xq-plan`, `urdr-xq-exec`: tumbling and sliding window clauses in FLWOR expressions (P1-03).
- `urdr-collation`: code point, HTML ASCII case-insensitive and UCA collations
  with URI parameters on ICU4X, including the Czech tailoring; sort keys that
  order like their collation; accent- and case-folded keys for search indexes,
  so `vesmir` matches `VESMÍR` (P1-06).
- CI: a new `conflicts.yml` workflow labels open pull requests that conflict with `main` as `has conflicts` and comments once, so their authors know to merge the latest `main`; the label comes off when the conflicts are gone.
- `urdr-engine`: database threads checkpoint between requests, after every 64 MB of log
  and after 30 s idle, so old versions are collected while the server runs (P1-10).
- `urdr-txn`: `Database::checkpoint_if_due` and `Database::log_since_checkpoint` (P1-10).
- `urdr-engine`: `Session::compact_database` compacts a database on its
  thread, between requests, so its files shrink to what the data needs;
  an import of 16 MB of XML or more compacts at its end (decision `compaction-schedule`).
- `urdr-server`: the `CompactDatabase` protocol request, `urdr compact DB`,
  `\compact DB` in the shell, and `urdr import --compact` / `--no-compact`.
- `urdr-txn`: `Database::compact_into` copies a database, packed and
  without old versions, into fresh files that the next open swaps in,
  crash-safely, so the data file really shrinks (decision 77).
- `urdr-wal`: `Wal::file_names` and `Wal::remove_files` list and delete a
  log's files.
- `urdr-txn`: compacted records are stored settled, with a 1-byte header
  instead of 17 bytes, and behave like any old commit (decision 78).
- `urdr-nodestore`: stored documents are compressed chunk by chunk with
  LZ4 when that makes them smaller; in the 10 MB dictionary they take
  0.57 times the XML size instead of 1.23 (decision `chunk-compression`,
  P1-10).
- `urdr-bench`: `urdr-dictbench` reports the log bytes a load writes and where
  the disk space goes (each index, the documents, page slack and old
  versions, the log file), and the dictionary benchmark job sends lookup
  latencies, load time, size on disk, log volume, memory and the size
  breakdown to the chart notebook.
- `urdr-bench`: add `urdr-dictbench`, the dictionary workload of `docs/benchmarks.md`
  (bulk load with indexes, exact and prefix lemma lookups, undeclared path lookups),
  run nightly at 100 MB and weekly at 1 GB (P1-12, P1-14).
- `urdr-index`: `RangeIndex::first` returns the first nodes in index order, reading
  only as much of the index as it needs (P1-14).
- `urdr-txn`: `VTree::range_limit` reads the first records of a key range (P1-10).
- `urdr-bufmgr`: the clock hand no longer gives up with "buffer pool exhausted" while it is
  still writing dirty pages back that other tasks keep changing.
- `urdr-fulltext`: analyzers for full-text search: words at Unicode
  boundaries, folded like the value index, medieval Latin spelling rules,
  stop words for Czech, Latin and English kept but marked, and the
  analyzer chosen by the inherited `xml:lang` (decisions
  `fulltext-stop-words` and `medieval-latin-rules`, FT-01).
- `urdr-fulltext`: the full-text index: units picked by path, words that
  break at every element except listed inline ones (TEI `hi`, `expan` and
  similar by default), one reading of each TEI `choice`, positions for
  phrases, prefix search, `AND`/`OR`/`NOT`, BM25 ranking and snippets, in
  versioned B+trees updated with the documents (decisions
  `fulltext-inline-elements`, `fulltext-default-inline` and
  `fulltext-choice-readings`, FT-02).
- `urdr-catalog`: declare, drop and list full-text indexes per collection;
  they are kept up to date on every store and delete and rebuilt when the
  analyzer or fold version changes (FT-02).
- `urdr-fulltext`: pack each word's postings of many documents into shared
  records before compacting, which takes the full-text index from 0.80× to
  0.35× the XML in the dictionary benchmark; `urdr-catalog` gains
  `pack_fulltext`, and the engine runs it before every compaction
  (decision `fulltext-shared-records`, FT-02).
- `urdr-fulltext`: postings name units by their number within the
  document instead of their full label, a quarter less space for the
  full-text index (0.80× the XML in the dictionary benchmark, from 1.07×);
  existing indexes are rebuilt when the database opens (FT-02).
- `urdr-txn`: collect garbage at every checkpoint: free undo pages no
  snapshot in use can need and remove deleted records for good, so the
  data file stops growing under updates (P1-10).
- `urdr-txn`: snapshots are now registered while they live, so
  `Snapshot` is `Clone` instead of `Copy`; drop it when a read ends
  (P1-10).
- `urdr-bufmgr`: page splits are logged as one `BTREE_SPLIT` record describing the cut,
  with only the new page's bytes, and pages are cut near the end when keys arrive in
  order, so they stay 90% full (decision 71).
- `urdr-wal`: records leave out runs of 64 or more zero bytes (flag bit 0), mostly the
  empty middle of page images. Together these cut the log of a 10 MB dictionary load
  from 875 MB to 404 MB.
- `urdr-index`: add the always-on path summary and path index, updated in
  the same transaction as the data; name queries such as `//lemma` merge
  the paths that end in the name (P1-14a).
- `urdr-catalog`: keep the path index up to date when documents are
  stored, replaced and deleted (P1-14a).
- `urdr-nodestore`: return the stored document from `store_xml_doc` and
  `store_events_doc`, and look up names by ID with `name_by_id` (P1-14a).
- `urdr-index`: find values by their accent- and case-folded form, so
  `vsemir` finds `všemír`; value lookups take a `KeyForm` (P1-14b).
- `urdr-catalog`: rebuild the value index when it was built with another
  fold version (P1-14b).
- `urdr-index`: add the automatic path-value index with exact keys; every
  element and attribute is indexed by its value, cut to 200 bytes, with
  re-checks for longer values (P1-14b).
- `urdr-catalog`: keep the value index up to date when documents are
  stored, replaced and deleted, and skip it for collections that turn
  indexing off (P1-14b).
- `urdr-index`: add declared range indexes with typed and composite keys
  computed by XQuery expressions through a pluggable `KeyEvaluator`
  (P1-14c).
- `urdr-catalog`: declare, build, drop and maintain range indexes per
  collection in the same transaction as the documents (P1-14c).
- `urdr-nodestore`: `NodeStore::read_partial` reads only the chunks holding the given
  nodes' subtrees and ancestors, so a lookup no longer decodes a whole document
  (P1-12, decision 61). `urdr-dictbench` reads its hits this way.
- `urdr-engine`: database threads checkpoint after 256 MB of log instead of 64 MB, since
  each checkpoint makes the next change to every page log a full image (decision 62).
- `urdr-index`: the path index keeps one list of node labels per path and
  document instead of one entry per node: 0.13 times the XML size instead
  of 1.01 in the 10 MB dictionary, and a 30% faster load; an index of the
  older layout is rebuilt when the catalog opens (decision `path-index-lists`, P1-14a).
- `urdr-index`: the range index no longer keeps a second copy of each
  entry to find a document's entries; it computes them again on removal,
  checked against a per-document count and checksum, and reads the whole
  index when they no longer match; an index of the older layout is rebuilt
  when the catalog opens (decision `range-index-removal`, P1-14c).
- `urdr-bufmgr`: a leaf whose keys arrive in order in its middle is split
  where they arrive instead of in the middle, so pages behind each run stay
  nearly full; a 10 MB dictionary load needs 12% fewer leaf pages (P0-18).
- `urdr-storage-page`: `PageStore::trim` shortens the data file to the
  pages in use, and compaction calls it on the copy, so a compacted
  database keeps no room reserved ahead (P1-10).
- `urdr-wal`: new databases use 16 MiB log segments instead of 64 MiB, so
  the log takes 16 MiB at rest (P1-10).
- `urdr-index`: the path-value index keeps one entry per node, keyed by the
  folded value with the exact value beside it, and a small marker instead of
  the text of elements that only wrap other elements, so it takes about half
  the space. Existing indexes are rebuilt on open (decision 74).
- `urdr-collation`: `fold_prefix` gives the folded key that every value
  starting with an exact prefix begins with.
- `urdr-index`: nodes of one document with the same path and folded value
  share one value index entry, and document IDs in its keys take only
  their significant bytes; an index of the older layout is rebuilt when
  the catalog opens (decision `value-index-lists`, P1-14b).
- `urdr-nodestore`: add ORDPATH labels with a byte-aligned, order-preserving
  encoding (P1-11, slice 1).
- `urdr-txn`: add snapshot-isolation transactions over undo pages and a
  transaction status array, with group commit, rollback on abort and after
  a crash, and a crash suite (P1-10, slice 1).
- `urdr-storage-api`: add the undo and transaction status page types behind
  the incompatible feature flag `INCOMPAT_MVCC_UNDO` (P1-10).
- `urdr-nodestore`: store documents as chunks with a label directory, keep
  declarations, entity references and CDATA exactly, and read documents
  back as a `TreeSource` (P1-12, slice 1).
- `urdr-catalog`: add transactional collections, XML documents and binary
  resources (P1-13, slice 1).
- `urdr-xml-validate`: run the W3C XML Schema test suite (`w3c/xsdtests`, about 41,700
  cases) with a harness that applies the suite's version and status rules for an XSD 1.1
  processor and reports results per test set; `scripts/fetch-xsdtests.sh` fetches it at a
  pinned commit (SA-00, part 1). See `docs/testing/xsdtests.md`.
- `urdr-xml-validate`: `xs:include` and `xs:import` through a
  `SchemaResolver` the caller supplies (`xsd::load_with`), with chameleon
  includes, cycles read once, and the XML namespace's attributes built in
  (SA-01).
- `urdr-qt3-runner`: environment schemas may include and import other
  schema documents of the suite (SA-07).
- `urdr-xml-validate`: read XSD schema documents into components with
  `xsd::load`: element and attribute declarations, complex types with
  model groups or simple content, built-in and list types, and
  conditional inclusion; the W3C suite harness now runs it (SA-01, first
  part, schema slice).
- `urdr-xml-validate`: reject invalid schemas: schema documents are
  checked against the schema for schema documents, content models for
  Unique Particle Attribution and Element Declarations Consistent, and
  names in other namespaces need an import; global components are built
  in document order (SA-01).
- `urdr-xml-validate`: user-defined simple types: restrictions with
  every facet but `xs:assertion`, lists and unions, checked against their
  base types when a schema loads and applied to values when a document
  is validated; IDs and IDREFs inside lists and unions count (SA-02).
- `urdr-xsd-types`: `restriction` module with the constraining facets and
  XML Schema's equality and order of values (SA-02).
- `urdr-xsd-regex`: `Regex::xsd` compiles patterns in XML Schema's own
  dialect; the surrogate blocks match nothing instead of failing to
  compile (SA-02).
- `urdr-xdm`: atomic values can link to a schema-defined atomic type
  (`AtomicValue::schema_type`, `SchemaTypeId`), a small number into a
  process-wide list, so values stay 40 bytes (SA-02).
- `urdr-xml-validate`: values validated against a user-defined atomic
  type link to it; list items to the item type, union values to the
  member type that accepted them (SA-02).
- `urdr-xml-validate`: validate documents against an XSD schema with
  `xsd::validate`, which gives a typed tree: type annotations, typed
  values, `nilled`, `is-id` and `is-idrefs` per node; content models,
  built-in and list values, attributes, `xsi:nil`, abstract types and
  XSD 1.1 IDs (SA-03, first part, schema slice).
- `urdr-xdm`: `TreeSource::typed_value` returns `None` for nodes without
  a typed value, such as elements with element-only content (SA-04).
- `urdr-xdm`: nodes have a type annotation, typed value, `nilled`, `is-id` and `is-idrefs`
  (`TypeAnnotation`, `SchemaType`, new `TreeSource` methods with untyped defaults), so
  validated trees can type their nodes (SA-04, part 1; decision `type-annotations`).
- `urdr-xq-exec`, `urdr-xq-functions`: atomizing a node gives its typed
  value, so queries over validated documents compute with the schema's
  types (`FOTY0012` for element-only content); `fn:nilled`, `fn:id`,
  `fn:element-with-id` and `fn:idref` read the properties validation
  sets (SA-04, schema slice).
- `urdr-qt3-runner`: environments with schemas load them and validate
  their `strict` sources, so their tests run on typed documents (SA-07,
  schema slice).
- `urdr-xml-validate`: plan the schema awareness and validation track, packages SA-00 to
  SA-14: XSD 1.1 with typed queries, RELAX NG, Schematron, DTD validation and static
  typing (`docs/work-packages/schema.md`), with decisions `xsd-version`,
  `schema-types-in-memory`, `schema-sources`, `schema-languages`, `static-typing`,
  `validation-functions` and `schematron-xslt-parts`.
- `docs`: user guide refresh for 21 Nov 2026: a backups and restore page,
  the shell's `auto` output method, value index rebuilds and the deferred
  value index for bulk imports, MySQL in the comparison, and the latest
  disk size, p99 and QT3 numbers (decision `user-guide`).
- CI: pull request labels add costly checks on demand (decision `ci-labels`): `ci: windows` runs the tests and crash simulations on Windows, `ci: bench` the benchmarks, `ci: fuzz` the fuzz targets, `ci: simulation` the 10,000-seed crash simulations, and `ci: everything` all of them. macOS stays release-only. A new `extras.yml` workflow runs them; `ci-labels.yml` creates the labels.
- CI: pull requests run the QT3 report, TypeScript client and `cargo deny` jobs only when the change touches what they check (`scripts/ci-select.py`); the `ci: qt3`, `ci: typescript` and `ci: deny` labels force them, and pushes to `main` run everything. The test job builds the storage crates with light optimisation, about 30% faster.
- Docs: automatic path index decision (24) and the MySQL comparison benchmark gate in `docs/benchmarks.md`.
- Docs: Phase 1 work packages in `docs/work-packages/phase-1.md`, with the design decisions they rest on.
- Architecture: round-trip fidelity and mixed-namespace invariants (21, 22); dictionary and TEI benchmark gate in `docs/benchmarks.md`.
- Docs: full-text search and XSLT 3.0 tracks in `docs/work-packages/`, with their packages and pending decisions.
- Test data: real dictionary and TEI fixtures in `testdata/fixtures/` for round-trip, mixed-namespace and benchmark tests; decision log entries 19 to 23.

