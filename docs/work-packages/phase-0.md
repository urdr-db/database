# Phase 0: Foundations

Goal: the test harnesses exist, the query front end parses every QT3 query, and the custom page store survives crash and simulation runs on all three platforms.

**Gate to Phase 1** (approved by the maintainer):
- `urdr-qt3-runner` runs the full QT3 catalog and publishes a report.
- Every QT3 test query either parses or fails with the exact expected static error.
- The page store and WAL pass crash-injection, torn-write and simulation suites on Linux, macOS and Windows.

Packages can run in parallel unless a dependency is listed. Each package lists the crate it lives in, what done means, and what it must not touch.

## Harness lane

### P0-01 QT3 test data and catalog reader
- **Crate:** `urdr-qt3-runner`
- **Do:** script `scripts/fetch-testdata.sh` that downloads the W3C QT3 suite at a pinned commit into `testdata/qt3/`; parse `catalog.xml` and test-set files into Rust structs (test cases, environments, dependencies, expected results).
- **Done when:** the reader loads every test set without error and a unit test checks the total test-case count against the pinned catalog.
- **Must not:** commit the suite into the repository.

### P0-02 QT3 runner skeleton and report
- **Crate:** `urdr-qt3-runner`. **Depends on:** P0-01.
- **Do:** run each test against a pluggable `Processor` trait, filter by spec (`XP31`, `XQ31`) and feature dependencies, record pass, fail, error or not-applicable, write JSON and HTML reports per test set.
- **Done when:** a stub processor that always fails produces a complete report; CI publishes the report as an artifact.

### P0-03 Holdout split
- **Crate:** `urdr-qt3-runner`. **Depends on:** P0-01.
- **Do:** deterministic split of QT3 into a visible set and a 10% holdout set, keyed by a secret seed provided in CI only.
- **Done when:** the runner can report on either set; the holdout list is not derivable from the repository.

### P0-04 Deterministic simulation harness
- **Crate:** `urdr-sim`
- **Do:** seeded scheduler, simulated clock, simulated disk with injectable faults (lost writes, torn writes, reordered fsync, full disk), and a test API that replays any failure from its seed.
- **Done when:** a toy key-value store running on the simulated disk detects an injected lost write and reproduces it from the printed seed.

### P0-05 Crash-injection harness
- **Crate:** `urdr-crashtest`
- **Do:** run a workload in a child process, kill it at random points, restart, and verify a user-supplied invariant; works on Linux, macOS and Windows.
- **Done when:** the harness runs in CI on all three platforms against a toy file-based store.

### P0-06 Benchmark baseline
- **Crate:** `urdr-bench`
- **Do:** XMark document generator (or fetch of pre-generated files) at scale factors 0.01 to 1; criterion setup; nightly CI job storing results.
- **Done when:** a parse-only benchmark over XMark runs and results are archived per commit.

## Language lane

### P0-07 XDM core types
- **Crate:** `urdr-xdm`
- **Do:** `Item`, `Sequence`, atomic value enum, node handle trait (abstract over storage), map and array values, function item placeholder.
- **Done when:** property tests cover sequence construction and equality; rustdoc on all public items.

### P0-08 XSD atomic types and casting
- **Crate:** `urdr-xsd-types`. **Depends on:** P0-07.
- **Do:** all XSD 1.1 built-in primitive and derived types used by XPath 3.1, lexical parsing, canonical output, casting table.
- **Done when:** QT3 test sets `prod-CastExpr` and `op-*` comparison sets that need no other features pass at 90%+ (run through a temporary evaluator or unit-level harness).
- **Notes:** XML Schema 1.1 rules apply where 1.0 differs (decision D15). The harness is `crates/urdr-xsd-types/tests/qt3_cast.rs`; see `docs/query/xsd-types.md`.

### P0-09 XPath/XQuery lexer
- **Crate:** `urdr-xq-syntax`
- **Do:** context-sensitive lexer (direct constructors, string templates, pragmas, comments) with source spans.
- **Done when:** every QT3 query tokenizes; fuzzing for 10 minutes in CI finds no panics.

### P0-10 XPath 3.1 and XQuery 3.1 parser
- **Crate:** `urdr-xq-syntax`. **Depends on:** P0-09.
- **Do:** recursive-descent parser for the full XQuery 3.1 grammar (XPath as a subset), AST with spans, version tag on each grammar rule, standard static errors.
- **Done when:** gate criterion: every QT3 query parses or fails with the expected static error code; parse-print-parse round trip holds for all parsable queries.

### P0-10b Static analysis errors
- **Crate:** `urdr-xq-analyze`, with built-in function signatures in `urdr-xq-functions`. **Depends on:** P0-10.
- **Do:** static context (namespaces, in-scope variables, known functions, collations, decimal formats, base URI) built from the prolog, module imports and an external context; name resolution for variables, functions, types and QNames; every remaining static error of XQuery 3.1 and XPath 3.1 that needs no static typing (for example `XPST0008`, `XPST0017`, `XPST0081`, `XPST0051`, `XPST0080`, `XQST0045`, `XQST0049`, `XQST0070`). Built-in function signatures carry the language version they first appear in.
- **Done when:** completes the Phase 0 gate. Every applicable QT3 test whose expected result is only static errors fails analysis with one of the expected codes, and analysis raises no static error on any test that expects a value or only dynamic errors. Static error codes that a query raises at run time through `fn:error` are dynamic and out of scope. Features Urdr does not offer yet (schema import and validation, static typing) are reported as unsupported dependencies.
- **Must not:** evaluate queries, or add static typing beyond what the listed errors need.

### P0-11 XSD regex translator
- **Crate:** `urdr-xsd-regex`
- **Do:** translate XSD/XPath regex syntax and flags (`s`, `m`, `i`, `x`, `q`) to `regex`, with `fancy-regex` and a step limit for back-references (decision D10), reporting `FORX0002` for invalid patterns.
- **Done when:** QT3 `fn-matches`, `fn-replace`, `fn-tokenize` regex-syntax cases pass at the unit level.

### P0-12 XML parser layer
- **Crate:** `urdr-xml-parse`
- **Do:** streaming parser on `quick-xml` with namespace resolution, well-formedness errors, DTD handling with expansion and depth limits, no external entity resolution by default.
- **Done when:** the W3C XML conformance suite's well-formedness cases pass at 95%+; XXE and billion-laughs corpus is rejected.
- **Notes:** events keep entity references, CDATA sections and the DOCTYPE (decision D16, invariant 21). The suite comes from `scripts/fetch-xmlconf.sh`.

## Storage lane

### P0-13 Storage API
- **Crate:** `urdr-storage-api`
- **Do:** `StorageBackend` trait, page IDs, page buffers, error types, format version constants.
- **Done when:** reviewed by the maintainer (format-defining).

### P0-14 In-memory backend
- **Crate:** `urdr-storage-mem`. **Depends on:** P0-13.
- **Done when:** passes the shared backend conformance tests (written in this package, reused by P0-17).

### P0-15 Platform I/O
- **Crate:** `urdr-io`
- **Do:** async file abstraction with io_uring (Linux), IOCP (Windows), thread-pool (macOS) backends; durable flush per platform (`fdatasync`, `F_FULLFSYNC`, `FlushFileBuffers`); direct I/O where available; a simulated backend for `urdr-sim`.
- **Done when:** the same I/O test suite passes on all three platforms and on the simulated backend.

### P0-16 Write-ahead log
- **Crate:** `urdr-wal`. **Depends on:** P0-13, P0-15.
- **Do:** log record format with checksums, group commit, checkpoints, recovery.
- **Done when:** crash and simulation suites show no lost committed records across 10,000 seeded runs per platform.

### P0-17 Page store
- **Crate:** `urdr-storage-page`. **Depends on:** P0-13, P0-15, P0-16.
- **Do:** file layout with versioned header, page checksums, free-space management, B+tree page format.
- **Done when:** passes backend conformance tests from P0-14 plus crash, torn-write and simulation suites on all platforms.

### P0-18 Buffer manager
- **Crate:** `urdr-bufmgr`. **Depends on:** P0-17.
- **Do:** page cache in the LeanStore or vmcache style with eviction and dirty-page tracking, integrated with the WAL.
- **Done when:** simulation suite passes with cache sizes from 8 pages to the full data set; a benchmark shows hit-path latency.

### P0-18b B+tree
- **Crate:** `urdr-bufmgr` (module `btree`). **Depends on:** P0-17, P0-18. Added by the maintainer after P0-18.
- **Do:** a B+tree on the buffer manager over the node page format of P0-17: lookup, range scans along the leaf chain, insert with splits that move up the tree, delete. Optimistic walks that restart when a page changed underneath; empty leaves are freed, pages are never merged. Every change is logged: a short note per put or delete, a full page image on a page's first change after a checkpoint, and one record for all pages a split rewrites. Recovery replays the log into the page store.
- **Done when:** a simulation suite of random inserts, deletes and scans matches a sorted map with caches from 8 pages to the whole tree, and a crash suite shows that after recovery the tree holds exactly the changes of a log prefix that includes every acknowledged one, over 10,000 seeds nightly.
- **Must not touch:** the page file format, apart from new WAL record kinds for tree changes.

## Interfaces lane

### P0-19 Protocol message schema
- **Location:** `spec/protocol/`
- **Do:** choose the schema format (proposal with options for maintainer review), write the handshake, auth, query, result-chunk, cancel and error messages, and generate Rust and TypeScript codecs.
- **Done when:** maintainer approves the spec; generated codecs round-trip every message in both languages using shared test vectors.
