# Phase 1: MVP

Goal: a usable single-node database. Documents are stored on the page store with MVCC transactions, queried with XPath 3.1 and XQuery 3.1, and reached through the wire protocol, the HTTP API, the TypeScript client and the shell. The dictionary workload meets its benchmark gates, including the comparison with the current MySQL site.

**Gate to Phase 2** (approved by the maintainer):
- Everything in the MVP definition of the development plan works end to end: databases, collections, XML documents and binary attachments with create, read, update, delete and bulk import; XML and JSON results; `EXPLAIN`; users, roles and grants; query sandbox and resource limits.
- 80% or more of applicable XP31 and XQ31 tests pass on the visible set, and the holdout pass rate is within 3 points of it.
- The dictionary and TEI gates and the MySQL comparison gate in `docs/benchmarks.md` are green.
- Crash, simulation and isolation suites pass on Linux, macOS and Windows.
- One scenario suite passes through the TypeScript client, the HTTP API and the shell.

Packages can run in parallel unless a dependency is listed. Packages marked **review** change areas that `CLAUDE.md` lists for the maintainer's review.

## Design decisions this phase rests on

| ID | Question | Status |
| --- | --- | --- |
| D1-1 | How nodes are laid out in pages | Decided (decision 25): documents stored as compact chunks of consecutive nodes in document order; every node keeps its ORDPATH ID, and a per-document chunk directory maps ID ranges to chunks |
| D1-2 | Where old versions live for MVCC | Decided (decision 26): the newest version of each record (a node chunk, a directory entry, an index entry) stays in place; older versions sit in an undo chain behind it, removed by garbage collection once no snapshot needs them |
| D1-3 | How the evaluator runs queries | Decided (decision 27): lazy, pull-based iterator interpreter over a logical plan; compiling hot paths may come later if benchmarks need it |
| D1-4 | Build order | Decided (decision 28): a thin end-to-end slice first (below), then widen each package |

All four are recorded in `docs/decisions.md`.

## Slice 1: end to end before wide (decision 28)

Before any package widens, each lane builds the smallest part of its packages that lets this scenario run in CI:

1. The TypeScript client connects to `urdr` over TLS and authenticates.
2. It creates a database and a collection and stores `testdata/fixtures/haller1_0001-0017.xml`.
3. It runs `//lemma[. = 'všemír']/ancestor::entry/@num` and gets `["1"]` back as JSON.
4. It fetches the stored document as XML, and the result is canonical-equal to the fixture.
5. The server is killed and restarted, and steps 3 and 4 still pass.

The slice parts are: P1-01 tree and P1-04 `xml` and `json` output; P1-02 and P1-03 for path expressions, general comparisons and attribute and ancestor axes only; P1-10 single-writer commit and snapshot reads; P1-11 labels without careting; P1-12 load and read of chunks; P1-13 databases, collections and documents; P1-20 `store` and `query`; P1-21 one built-in admin user with SCRAM; P1-22 handshake, auth and query; P1-24 connect, store and query. Indexes, functions, the HTTP API and the shell come after.

The scenario lives in `tests/slice1/` and runs in CI from the first pull request that makes it pass. Every slice part is a normal pull request in its own package and lane; an agent marks it "slice 1" in the title. Widening a package starts once the scenario is green.

## Language lane

These packages need no storage: the evaluator runs on in-memory trees first, so conformance work starts now.

### P1-01 In-memory XDM tree
- **Crate:** `urdr-xml-parse` (module `tree`).
- **Do:** build an immutable in-memory tree from parser events that implements `urdr_xdm::TreeSource`: all seven node kinds, in-scope namespaces, base and document URIs, document order by node index. Used for `fn:doc`, `fn:parse-xml`, constructed nodes and QT3 source documents.
- **Done when:** every QT3 environment source document loads; property tests check document order, parent and sibling links and string values against a reference walk; round trip through P1-04 serialization is canonical-equal for the XML conformance suite's valid documents and both fixtures in `testdata/fixtures/`.
- **Must not touch:** the `TreeSource` trait signature without a separate pull request that updates every implementation.

### P1-02 Query plan
- **Crate:** `urdr-xq-plan`.
- **Do:** lower the analyzed AST to a logical plan; constant folding, path step merging, predicate push-down, early `fn:exists`/`fn:empty` cut-offs; a hook where index rules (P1-14) replace path steps with index scans; `EXPLAIN` text and JSON output.
- **Done when:** every QT3 query that passes analysis lowers to a plan without error; `EXPLAIN` golden tests cover each plan operator; the rewrite rules are checked by evaluating rewritten and unrewritten plans on QT3 inputs and comparing results.

### P1-03 Evaluator core
- **Crate:** `urdr-xq-exec`. **Depends on:** P1-01, P1-02.
- **Do:** run plans as lazy, pull-based iterators (decision 27), so `head`, `exists` and positional predicates stop early: FLWOR (including window and group by), path expressions and axes, predicates, comparisons, arithmetic, conditionals, quantifiers, `try`/`catch`, typeswitch, constructors (direct and computed), maps, arrays, inline and partial functions, dynamic calls, string templates. Dynamic errors carry W3C codes and source spans. Implements the QT3 runner's `Processor`.
- **Done when:** the QT3 report runs through the evaluator in CI; XP31 reaches 60% and XQ31 50% of applicable tests on the visible set (functions arrive in P1-05 and push this to the gate).
- **Must not:** special-case test names or queries.

### P1-04 Serialization 3.1
- **Crate:** `urdr-xml-serialize`.
- **Do:** the `xml`, `xhtml`, `html`, `text`, `json` and `adaptive` methods with all serialization parameters, character maps, and a canonical-XML writer for round-trip tests.
- **Done when:** QT3 serialization test sets pass at 90%+; canonical XML output matches the W3C C14N 1.1 examples; serializing either fixture after parsing gives canonical-equal output.

### P1-05 Functions and operators
- **Crate:** `urdr-xq-functions`. **Depends on:** P1-03. Split into one pull request per family; each family can be a separate agent.
- **Families:** (a) strings and URIs; (b) numerics and math; (c) dates, times and durations, with formatting; (d) sequences, aggregates and comparisons with collations; (e) nodes, QNames, IDs and documents; (f) maps, arrays, JSON (`parse-json`, `json-to-xml`, `xml-to-json`); (g) higher-order functions, `sort`, `fn:transform` stub that reports the feature as missing; (h) regex functions on `urdr-xsd-regex`.
- **Done when (each family):** the matching `fn-*`, `math-*`, `map-*`, `array-*` and `op-*` QT3 test sets pass at 85%+; together with P1-03, XP31 and XQ31 reach the gate's 80%.

### P1-06 Collations
- **Crate:** `urdr-collation`.
- **Do:** codepoint, HTML ASCII case-insensitive and UCA collations with URI parameters (strength, alternate, numeric) on ICU4X; a Czech tailoring (`ch` after `h`); sort keys and accent- and case-folded keys for index use.
- **Done when:** QT3 collation tests pass at 90%+; Czech ordering tests from the fixtures pass; folded keys make `vesmir` equal `VESMÍR`; sort keys order like the collation under a property test.

### P1-07 Direct XML-to-JSON mapping
- **Crate:** `urdr-xml-serialize`, with the function in `urdr-xq-exec` and the option in `urdr-http-api`. **Depends on:** P1-04, P1-05.
- **Do:** the mapping of decision `xml-to-json` (`docs/decisions/xml-to-json.md`), which turns any XML into plain JSON objects with no XML strings in them, as a function `urdr:to-json($nodes, $options)`, as an output option for the engine and protocol, and as `?json=direct&arrays=sense,example` on `POST /v1/query`:
  - an element is a member named by its prefixed name; attributes are `"@name"` members; an element with only text is a string; an empty element without attributes is `""`;
  - repeated sibling elements of one name become an array, and so does every element named in `arrays`, even when it occurs once;
  - mixed content keeps both forms: `"#text"` is the whole text, `"#content"` the parts in order, strings and objects: `<example>Vidím <hi>nebe</hi> plné hvězd.</example>` gives `{"example": {"#text": "Vidím nebe plné hvězd.", "#content": ["Vidím ", {"hi": "nebe"}, " plné hvězd."]}}`;
  - values stay strings; whitespace-only text between elements, comments, processing instructions and namespace declarations are left out.
- **Done when:** both fixtures map without a single XML string, and a dictionary entry's senses read as `entry.sense[0]` with `arrays=sense`; mixed content gives `#text` equal to the element's string value; documented with examples in `docs/http-api.md`.

## Data services lane

Every package here is **review** (`urdr-txn`, `urdr-nodestore`).

### P1-10 Transaction manager
- **Crate:** `urdr-txn`. **Review.**
- **Do:** begin, commit and abort with snapshot isolation by default and serializable (SSI) opt-in; commit timestamps through the WAL with group commit; undo chains (decision 26) with version visibility per snapshot; write-write conflict detection; garbage collection of versions no snapshot can see; time, randomness and scheduling from `urdr-sim` sources.
- **Done when:** an isolation checker (Elle-style history analysis) run under `urdr-sim` finds no snapshot-isolation anomalies in 10,000 seeds, and no serializability anomalies for SSI transactions; a crash suite shows committed transactions survive and uncommitted ones vanish; readers never wait for writers in a concurrency test.

### P1-11 ORDPATH node IDs
- **Crate:** `urdr-nodestore` (module `ordpath`). **Review.**
- **Do:** ORDPATH labels with careting for inserts between siblings, compact byte encoding whose byte order is document order, parent and ancestor tests on labels.
- **Done when:** property tests show byte order equals document order, and labels never change, after any sequence of up to 100,000 random inserts and deletes; a fuzz target decodes arbitrary bytes without panicking.

### P1-12 Node store
- **Crate:** `urdr-nodestore`. **Depends on:** P1-10, P1-11, D1-1. **Review.**
- **Do:** store documents parsed by `urdr-xml-parse` as chunks (decision 25): each chunk holds a run of consecutive nodes in document order in a compact encoding, sized to a few pages so one edit rewrites one chunk and a large document is many chunks; a per-document chunk directory (a B+tree on `urdr-bufmgr`) maps ORDPATH ranges to chunks, so any node ID resolves in one lookup and IDs never change when a chunk is rewritten or split (invariant 6); name and namespace dictionaries; whitespace, comments, processing instructions and namespace declarations kept exactly (invariant 21); a `TreeSource` implementation over a transaction snapshot; bulk load that writes pages in order.
- **Done when:** both fixtures and the XML conformance suite's valid documents round-trip canonical-equal; a property test shows node IDs and document order survive random edits that rewrite, split and merge chunks; navigation results match P1-01's in-memory tree on the same documents; a simulation suite of concurrent loads, reads and deletes passes 10,000 seeds; a bulk-load benchmark over the 1 GB dictionary is recorded.
- **Must not touch:** page file format or WAL record kinds without a format version bump (invariant 3).

### P1-13 Catalog
- **Crate:** `urdr-catalog`. **Depends on:** P1-10.
- **Do:** databases, collections, documents, binary resources and index definitions as transactional metadata; names, IDs, creation and change times; per-collection settings (automatic path index on or off, collation).
- **Done when:** create, rename and drop for each object are transactional (a crash suite and an abort test show no half-made objects); concurrent DDL and queries pass a simulation suite.

### P1-14 Indexes
- **Crate:** `urdr-index`. **Depends on:** P1-06, P1-12, P1-13. One pull request per index kind.
- **Do:** (a) path summary and name index, always on; (b) automatic path-value index on every element and attribute path, exact and folded keys, opt-out per collection (decision 24); (c) declared range indexes on typed, composite and computed keys; all updated in the same transaction as the data (invariant 9), built online for existing collections, and offered to P1-02 as index rules.
- **Done when:** property tests show every index equals a full scan of the data after random loads and deletes; the dictionary benchmark rows for exact, prefix and undeclared-path lookups meet their targets; `EXPLAIN` shows an index for every query in the dictionary workload.

## Engine and interfaces lane

### P1-20 Engine API
- **Crate:** `urdr-engine`. **Depends on:** P1-03, P1-12, P1-13 (works against `urdr-storage-mem` until they land).
- **Do:** the embeddable API: open a database directory, sessions, transactions, prepare and run queries with external variables, stream results as XDM items, cancel, resource limits (time, memory, result size); bulk import of files and directories (`urdr import`).
- **Done when:** a scenario suite stores both fixtures, queries them and gets the expected results through the API; cancel and limits stop runaway queries within 100 ms; rustdoc marks the crate unstable (invariant 20).

### P1-21 Users, roles and sandbox
- **Crate:** `urdr-security`. **Depends on:** P1-13. **Review.**
- **Do:** users, roles, GRANT/REVOKE at server, database and collection level; SCRAM-SHA-256 credentials; permission checks inside the storage access path (invariant 14); file, network and process capabilities off by default (invariant 15).
- **Done when:** a permission matrix test tries every operation as every role through the engine API and only allowed ones succeed; SCRAM passes the RFC 7677 test vectors.

### P1-22 Server and Ratatoskr
- **Crates:** `urdr-server`, `urdr-protocol`. **Depends on:** P1-20, P1-21 (a stub engine until they land).
- **Do:** tokio server with rustls TLS 1.3 and WebSocket, the handshake, SCRAM auth, query, result chunks, cancel and error flow from `spec/protocol`; back-pressure on result streams; configuration file and command-line flags.
- **Done when:** the protocol test vectors pass against the live server; a fuzz target on the frame decoder runs 10 minutes in CI without panics; 1,000 concurrent idle connections and 50 active query streams work on the reference machine.
- **Must not touch:** `spec/protocol` except through a separate **review** pull request.

### P1-23 HTTP API
- **Crate:** `urdr-http-api`. **Depends on:** P1-20, P1-21.
- **Do:** `/v1` endpoints for databases, collections, documents, binary resources and queries; XML or JSON chosen by `Accept`; OpenAPI description in `docs/`.
- **Done when:** the shared scenario suite passes over HTTP; the OpenAPI file validates and matches the routes in a test.

### P1-24 TypeScript client
- **Location:** `clients/typescript`. **Depends on:** P1-22.
- **Do:** connect over TLS or WebSocket, SCRAM auth, queries with external variables, streamed results as XML strings or JSON values, transactions, cancel; Node and browser builds; typed errors with W3C codes.
- **Done when:** the shared scenario suite passes against a live server in CI; the package builds for Node and browsers and is ready to publish to npm.

### P1-25 Shell
- **Crate:** `urdr-shell`. **Depends on:** P1-22.
- **Do:** interactive shell with history, completion, multi-line queries, pretty XML and JSON output, `EXPLAIN`, and one-shot mode for scripts.
- **Done when:** the shared scenario suite passes through one-shot mode.

### P1-26 Packaging
- **Location:** `.github/workflows`, `Dockerfile`. **Depends on:** P1-22. **Review** (CI).
- **Do:** static `urdr` binaries for Linux (musl), macOS and Windows; a Docker image; release workflow attaches them.
- **Done when:** a release dry run produces all artifacts and the Docker image passes the scenario suite.

### P1-27 Backup and restore
- **Crates:** `urdr-txn`, `urdr-engine`, `urdr-server`, `urdr-protocol`; `clients/typescript`. **Depends on:** P1-10 compaction, P1-22, P1-24. **Review** (`urdr-txn`, `spec/protocol`).
- **Do:** back up a database into the server's `backups/` folder with the compaction copy, without swapping it in; list, restore under a new name and delete backups (decision `database-backup`); the `BackupDatabase`, `ListBackups`, `RestoreDatabase` and `DeleteBackup` requests (spec/protocol §4c); the same in the engine API and the TypeScript client. The spec goes in first, in its own pull request.
- **Done when:** a database backed up while another connection writes to it restores to exactly the data committed before the backup began; a crash at any step of a backup or restore leaves no half-made backup or database; the permission rules of §4c hold for a manager, a reader and an administrator; the TypeScript client backs up, lists, restores and deletes against a live server.
- **Must not touch:** the on-disk format; a backup's files are an ordinary database directory.

### P1-34 Collections in queries
- **Crates:** `urdr-xq-plan`, `urdr-xq-exec`, `urdr-engine`. **Depends on:** P1-14a, P1-14b, P1-20. Requested by the maintainer (20 Nov 2026) so that dictionary-wide lookups run over the server, for the comparison with BaseX and eXist-db (P1-32).
- **Do:** (a) `fn:doc`, `fn:doc-available`, `fn:collection` and `fn:uri-collection` on stored documents, named as decision `collection-uris` says; index scans that start at them and value lookups (`=`, `eq`, `starts-with`) on the value index, reading only the documents with hits (decision `collection-reads`); `EXPLAIN` shows both. (b) The `fold` collation for accent- and case-insensitive `=`, `compare` and `starts-with`, answered by the value index's folded keys (decision `fold-collation`).
- **Done when:** (a) engine tests show path order, sub-collections, identity of `doc` and context nodes, `FODC0002`/`FODC0004`/`FODC0005`, names from external variables, permissions that hide unreadable collections, and an indexed lookup that succeeds under a memory limit the whole collection would exceed; a server test runs a collection query with no context document. (b) The comparison's exact and prefix lookups give BaseX's answers.
- **Must not touch:** the wire protocol; the on-disk format; QT3 catalogs.

## Benchmark lane

### P1-30 Dictionary and TEI data generator
- **Crate:** `urdr-bench`.
- **Do:** generate the 1 GB dictionary and TEI corpora with the shape of the fixtures in `testdata/fixtures/`, deterministic from a seed, at scale factors from 1 MB to 1 GB.
- **Done when:** generated data at every scale parses and its element and text statistics stay within 5% of the fixtures' ratios.

### P1-31 Workload and MySQL comparison
- **Crate:** `urdr-bench`. **Depends on:** P1-30, P1-20; the site's schema, import script and queries from the maintainer.
- **Do:** the `najdislovo` workload of paired SQL and XQuery queries, a MySQL 8 loader using the site's schema and import script, and the comparison job described in `docs/benchmarks.md`.
- **Done when:** every pair returns the same entries, and the nightly job publishes the comparison next to the other benchmarks.

### P1-32 Answer check against BaseX and eXist-db
- **Crate:** `urdr-difftest`. Requested by the maintainer (19 Nov 2026) as the first step of a comparison with other XML databases; a speed comparison can follow once indexes land.
- **Do:** a hand-run tool that loads the same dictionary and TEI documents (fixtures and P1-30 data) into Urdr, BaseX and eXist-db, runs the same query lists on all three, and reports every query where Urdr's answer differs from the references'. The references run outside the build (BaseX as a jar, eXist-db in Docker).
- **Done when:** the tool runs both query lists against BaseX 13 and eXist-db 6.4 and reports agreements, differences, features Urdr does not have yet, and queries where the references disagree; its comparison and report logic has unit tests.
- **Must not touch:** CI. The check needs Java and Docker and is run by hand until the maintainer decides otherwise.

### P1-33 Speed and size against BaseX and eXist-db
- **Crate:** `urdr-compare` (new, test layer; this package adds it to `layers.txt`), with `scripts/compare.sh`, `.github/workflows/compare.yml` and a `compare` mode in `scripts/chartbook.sh`. **Depends on:** P1-30, P1-32. Requested by the maintainer (20 Nov 2026); choices in decision `database-comparison`.
- **Do:** load the same generated dictionary into Urdr, BaseX 13 and eXist-db 6.4, each through its own bulk-load path and with the indexes an expert would declare, and measure load time, size on disk and p50/p95/p99 latency of the dictionary lookups over each server's network interface. Check that every database answering a lookup returns the same number of results. Run weekly at 100 MB and on demand; archive the JSON on `bench-results` and chart it.
- **Done when:** a run reports all three databases with matching result counts; lookups Urdr cannot answer yet (those that need `fn:collection`, decision 32, and FT-03) are reported as not supported and filled in when those land; the protocol clients and workload picking have unit tests.
- **Must not touch:** the dictionary benchmark (`urdr-dictbench`) and its charts, and `urdr-difftest`.

## Tracks that start in this phase

- **Full-text search** (`docs/work-packages/full-text.md`): FT-01 to FT-03 belong to Phase 1, because the dictionary gate includes a full-text row. The later packages run in Phases 2 and 3.
- **XSLT 3.0** (`docs/work-packages/xslt.md`) starts in Phase 2, once the query engine passes this phase's conformance gate.
- **Library modules stored in the database** (`docs/work-packages/modules.md`): `import module` of modules stored in a database, who may load them, and Studio publishing a project's modules (decision `module-imports`). Started on 25 Nov 2026; not part of this phase's gate.
- **XML Schema awareness** (`docs/work-packages/schema.md`): XSD validation, typed data and schema import in queries. Decision 20 placed it in Phase 2; the maintainer started it early, alongside this phase's conformance work. It is not part of this phase's gate.
