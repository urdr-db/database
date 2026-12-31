# Decisions, one file each

Decisions 1 to 78 are numbered rows in [`../decisions.md`](../decisions.md) and keep their numbers.

New decisions get a file here instead, so pull requests made in parallel never claim the same number or conflict at the end of one table:

- **Name:** `docs/decisions/<slug>.md`, a short lowercase name with hyphens that says what was decided, such as `xml-to-json.md`. Pick a slug no other file uses.
- **Citing:** write "decision `xml-to-json`" in code, docs and changelog fragments, as numbered decisions are cited as "decision 75".
- **Content:** a title, the date, then the choice in a few sentences, and what it updates or replaces, if anything. Add a row to the list below in the same pull request, kept in alphabetical order.

| Decision | Date | Choice |
| --- | --- | --- |
| [`access-methods`](access-methods.md) | 2026-11-23 | No WebDAV, XQJ, XML:DB or new language client before 1.0; the shell, HTTP API, protocol and the Rust and TypeScript clients are the ways in |
| [`analyze-string-zero-length`](analyze-string-zero-length.md) | 2026-11-24 | `xsl:analyze-string` runs on the public engine function `urdr:analyze-string`, which allows zero-length matches as XPath 4.0 does |
| [`backup-checksums`](backup-checksums.md) | 2026-12-22 | A backup carries the SHA-256 of its files, compared at a restore, at the end of an upload and by `urdr verify-backups` |
| [`backup-schedule`](backup-schedule.md) | 2026-11-28 | The server backs up every database, or those named, on a schedule set in `urdr.toml`, into a backups folder the operator chooses, keeping the newest scheduled backups and never deleting those made by hand |
| [`backup-transfer`](backup-transfer.md) | 2026-11-28 | Administrators copy a backup's files to a client over the protocol, a piece at a time, and upload such files to any server as a new backup made by hand; `urdr backup` and `urdr upload-backup` |
| [`best-hits-first`](best-hits-first.md) | 2026-11-21 | A query that needs only the first few full-text hits passing its filters reads the best few first, and all of them only if too few pass |
| [`binary-store`](binary-store.md) | 2026-11-23 | `StoreDocument` and `RetrieveDocument` store and fetch binary resources byte for byte (protocol 1.6), in every client and in transactions |
| [`bulk-import`](bulk-import.md) | 2026-11-21 | A big import builds the value index once at its end, with the collection's index off meanwhile |
| [`caller-thread-decode`](caller-thread-decode.md) | 2026-11-25 | The database's thread only fetches stored chunks, in batches of about 256 KiB; the caller's thread decodes them; a compaction waits for reads between batches |
| [`checkpoints-beside-jobs`](checkpoints-beside-jobs.md) | 2026-12-23 | A checkpoint writes its pages while the database's thread runs other requests; beside clients that change too much for a compaction to follow, changes are slowed down until it has ended |
| [`chunk-compression`](chunk-compression.md) | 2026-11-20 | Stored document chunks are compressed with LZ4 when that makes them smaller |
| [`chunk-size`](chunk-size.md) | 2026-11-24 | Stored documents are cut into chunks of about 4 KiB, not 16 KiB, so index lookups decompress and scan less |
| [`ci-labels`](ci-labels.md) | 2026-11-20 | Labels add costly CI checks and force side jobs, which otherwise run only when the change needs them; labels stay in force, never skip checks, never run macOS |
| [`ci-skip-passed`](ci-skip-passed.md) | 2026-11-25 | On pull requests, each crate's tests, the QT3 and XSLT 3.0 reports and the TypeScript job are skipped when the same code already passed on the pull request or on `main` |
| [`ci-split`](ci-split.md) | 2026-11-21 | Changes only to the TypeScript client, Studio or Docker files skip the Rust jobs; Rust changes still run the TypeScript job for any crate the server uses |
| [`ci-test-parts`](ci-test-parts.md) | 2026-11-28 | CI builds the Rust tests once and runs them in four parts at the same time; the required `Test (ubuntu-latest)` check passes when all parts pass |
| [`client-parity-priorities`](client-parity-priorities.md) | 2026-11-24 | Tool parity gaps that need no server change are closed first: Studio's stylesheet messages and query variables, XPath, serialization, cancel and streaming in the Rust client and shell, a full `\transform` |
| [`collection-pieces`](collection-pieces.md) | 2026-12-22 | A query over a collection reads each document when it comes to it and lets go of it afterwards, in one pinned snapshot; it updates `collection-reads` |
| [`collection-reads`](collection-reads.md) | 2026-11-20 | Queries over collections read only the documents the path and value indexes find; other calls read whole documents within the memory limit |
| [`collection-uris`](collection-uris.md) | 2026-11-20 | `collection("db/path")` and `doc("db/path/name.xml")` name the database first; collections include sub-collections |
| [`compaction-schedule`](compaction-schedule.md) | 2026-11-20 | Compact on request and after imports of 16 MB of XML or more |
| [`conditional-store`](conditional-store.md) | 2026-11-21 | Every document has an opaque version; stores and deletes may require it and fail with `urdr:RES0004` (HTTP 412) when it changed |
| [`conformance-guard`](conformance-guard.md) | 2026-11-24 | A pull request fails when a QT3 or XSLT 3.0 case that passes on `main` no longer passes; the list of passing cases is an artifact of the latest `main` run |
| [`context-reads`](context-reads.md) | 2026-12-29 | A query that looks at its context document only through index scans has it read in part, for the nodes they find; one that uses none of it gets the document node alone |
| [`copy-in-pieces`](copy-in-pieces.md) | 2026-12-23 | A backup reads the database a piece at a time from one snapshot, between other requests, and writes the copy on its own thread; nothing else waits for it but index builds and compactions |
| [`coverage-tracking`](coverage-tracking.md) | 2026-11-24 | Test coverage is measured nightly and charted, never enforced: Rust with all test data and the TypeScript client |
| [`data-at-rest`](data-at-rest.md) | 2026-11-29 | Urdr does not encrypt stored files; data directory, backups and exports belong on encrypted storage, which the production guide explains |
| [`database-backup`](database-backup.md) | 2026-11-20 | Backups are packed server-side copies; restore creates a new database and needs the `admin` role |
| [`database-comparison`](database-comparison.md) | 2026-11-20 | Speed and size are compared with eXist-db and BaseX weekly at 100 MB, over each server's network interface, with matching indexes |
| [`decision-files`](decision-files.md) | 2026-11-20 | New decisions are one file each, named by slug |
| [`dependency-updates`](dependency-updates.md) | 2026-11-24 | Dependabot opens one minor-and-patch and one major update pull request per ecosystem and folder a month; RustCrypto crates move together |
| [`describe-schema`](describe-schema.md) | 2026-11-23 | Clients ask for a document's schema as an outline of elements, attributes and values with `DescribeSchema` (protocol 1.5), for an editor's suggestions |
| [`diagnostic-log`](diagnostic-log.md) | 2026-11-22 | The server writes its own events to standard error, as text or, on request, JSON lines |
| [`disable-output-escaping`](disable-output-escaping.md) | 2026-11-25 | `disable-output-escaping` marks text nodes in the data model, made with the public function `urdr:unescaped-text`; the serializer writes them as they are |
| [`disk-reserve`](disk-reserve.md) | 2026-12-23 | With less than 256 MiB of the disk free (`[storage] disk_reserve`), requests that add data are refused; reading, deleting and compacting go on, so there is always a way to make room |
| [`document-cache`](document-cache.md) | 2026-11-26 | The trees of the documents the last requests read whole are kept, up to 256 MiB, known by database incarnation and version; permissions are checked per request as before |
| [`documents-put-back`](documents-put-back.md) | 2026-12-22 | A query that holds more documents of collections than its memory limit has room for puts them back and reads them again when it needs them, instead of failing; they count at the size of their trees |
| [`dtd-validation`](dtd-validation.md) | 2026-11-23 | DTD validation checks the tree after parsing; the parser keeps the declarations and notes what a tree cannot show |
| [`english-stemming`](english-stemming.md) | 2026-11-24 | `using stemming` on English text uses the Snowball stemmer of `rust-stemmers`; a configured word list wins |
| [`entry-size-limit`](entry-size-limit.md) | 2026-11-21 | One B+tree entry stays limited to about 1 KB; whatever stores data cuts it into entries that fit, instead of overflow pages |
| [`evaluate-function-lookup`](evaluate-function-lookup.md) | 2026-11-26 | `fn:function-lookup` inside `xsl:evaluate` finds the XSLT functions (`document`, `key` and the rest), through a `function-lookup` option of `xpath:evaluate`; calling them by name there stays `XTDE3160` |
| [`exsl-document`](exsl-document.md) | 2026-11-28 | EXSLT's `exsl:document` is run as `xsl:result-document`, so XSLT 1.0 stylesheets such as DocBook's write their chunks; `version` is read as `output-version` |
| [`fn-transform`](fn-transform.md) | 2026-11-22 | `fn:transform` in a query reads its stylesheet and the documents it names when the call runs |
| [`fold-collation`](fold-collation.md) | 2026-11-20 | Accent- and case-insensitive matching is an Urdr collation equal to the value index's fold |
| [`folder-collections`](folder-collections.md) | 2026-11-28 | A `file:` URI given to `fn:collection` or `fn:uri-collection` names a folder: its `*.xml` files, or those `select` matches, with `recurse=yes` also in its folders; listed and read through the sandbox as `file:list` and `fn:doc` are |
| [`folder-import`](folder-import.md) | 2026-11-23 | A folder import stores the folder's contents in the given collection, sub-folders as sub-collections, and takes XML, schemas, stylesheets and query files; Studio's Upload folder does the same in the open collection |
| [`format-date-languages`](format-date-languages.md) | 2026-11-20 | Dates are formatted with English, Czech and German names; other languages fall back to English |
| [`document-versions`](document-versions.md) | 2026-12-29 | An edited document keeps its ID and gets a new version number beside it, so that later work can leave unchanged chunks and index entries in place; data format 2, converted once by `urdr upgrade` or by restoring an older backup |
| [`format-upgrade`](format-upgrade.md) | 2026-11-22 | Each database records a data-format version; old ones are refused until `urdr upgrade` backs them up and copies them into the new format |
| [`fulltext-boost-facets`](fulltext-boost-facets.md) | 2026-11-24 | `ft:search` gets a `boost` option by element name; facets are a documented `group by` recipe, not a function |
| [`fulltext-choice-readings`](fulltext-choice-readings.md) | 2026-11-20 | Full-text units read one reading of a TEI choice, the editor's by default |
| [`fulltext-common-pairs`](fulltext-common-pairs.md) | 2026-11-24 | The full-text index also keeps each two common words next to each other as one term, so phrases of common words read short lists |
| [`fulltext-default-inline`](fulltext-default-inline.md) | 2026-11-20 | Full-text indexes start with TEI elements that sit inside words as inline, in the TEI namespace or none |
| [`fulltext-functions`](fulltext-functions.md) | 2026-11-21 | Queries search full text with `ft:search`, `ft:score` and `ft:snippet` in `urn:urdr:ft` and a search-box syntax, searching the nodes directly when no index covers them |
| [`fulltext-inline-elements`](fulltext-inline-elements.md) | 2026-11-20 | Words break at every element in full-text units, except listed inline elements |
| [`fulltext-locations`](fulltext-locations.md) | 2026-11-24 | Full-text hits give their folio, column and line: `ft:snippet` attributes for its first match, and `ft:locate` for every matching word |
| [`fulltext-scope-1-0`](fulltext-scope-1-0.md) | 2026-11-24 | Full text FT-04 to FT-07 (proximity, fuzzy, folio and line, W3C Full Text, lemmas) come before a public 1.0, updating decisions 22 and 68 |
| [`fulltext-search-syntax`](fulltext-search-syntax.md) | 2026-11-24 | The search-box syntax adds `"a b"~5`, `a NEAR/5 b`, `?` and `*` wildcards and `~` fuzzy words, beside W3C Full Text on the same machinery |
| [`fulltext-shared-records`](fulltext-shared-records.md) | 2026-11-20 | Full-text postings are packed into records shared by many documents before compaction, and at once when an index is built over stored documents |
| [`fulltext-stop-words`](fulltext-stop-words.md) | 2026-11-20 | The full-text index keeps stop words; searches ignore them when ranking |
| [`fulltext-unit-lengths`](fulltext-unit-lengths.md) | 2026-11-21 | Every full-text posting carries its unit's number of words, so hits are ranked without reading the unit list, instead of keeping unit lengths in memory |
| [`fulltext-word-breaks`](fulltext-word-breaks.md) | 2026-11-24 | TEI milestones with `break="no"` join the word around them in full-text units, dropping whitespace and a line-end hyphen |
| [`greek-numbering-final-sigma`](greek-numbering-final-sigma.md) | 2026-11-28 | The format token `α` counts the 25 code points α to ω, with the final sigma `ς` as other processors do; with a Greek language it is the alphabet of 24 letters |
| [`hashed-write-locks`](hashed-write-locks.md) | 2026-11-27 | Write locks are kept by a secret-keyed 64-bit hash of the tree and key, not a copy of the key; a hash collision is a write conflict |
| [`http-scope`](http-scope.md) | 2026-11-23 | The HTTP API stays a data API; it adds opt-in raw query output, request logging and a health check, and administration stays in the shell and clients |
| [`image-scan`](image-scan.md) | 2026-12-25 | Trivy scans the Docker images before a release; a high or critical weakness with a fix stops it; binaries carry the list of their crates |
| [`implicit-timezone`](implicit-timezone.md) | 2026-11-20 | Queries take UTC as the implicit timezone, configurable per server and query |
| [`import-all-files`](import-all-files.md) | 2026-11-25 | A folder import keeps other files, byte for byte, only when asked (`--all`), never hidden ones; eXist-db's `__contents__.xml` backup descriptors are always skipped |
| [`index-admin`](index-admin.md) | 2026-11-23 | Range indexes and the value index switch are managed from every tool with `CreateRangeIndex`, `DropRangeIndex` and `SetCollectionSettings` (protocol 1.10), needing `manage` on the collection |
| [`index-check`](index-check.md) | 2026-12-29 | `urdr check` compares every index of a database with its documents, beside other work, and reports what does not match without repairing it (`CheckIndexes`, protocol 1.21) |
| [`kept-limits`](kept-limits.md) | 2026-11-28 | Administrators set the threads one query may use while the server runs; the server keeps the number, and a number in `urdr.toml` or on the command line holds over it |
| [`late-reads`](late-reads.md) | 2026-11-26 | `fn:doc` and `fn:doc-available` with a computed address read the document when asked, in the query's pinned snapshot; literal `document()` addresses are resolved when compiling; the threads of a query read such documents at the same time, and they stand in document order by address |
| [`lazy-records`](lazy-records.md) | 2026-11-25 | A document read from the store keeps its chunks' bytes and reads names, text and attribute values from them when asked; the list of records is built on first use |
| [`lemma-lists`](lemma-lists.md) | 2026-11-24 | Czech and Latin lemma lists come from UD Czech-CAC and Latin-LLCT (CC BY-SA) with ending rules; lemmas are indexed only where an index turns them on |
| [`list-indexes`](list-indexes.md) | 2026-11-21 | Clients list each collection's value index state and full-text indexes with `ListIndexes` |
| [`listing-requests`](listing-requests.md) | 2026-11-21 | Clients list databases and collections with `ListDatabases` and `ListCollection` protocol requests |
| [`live-query-check`](live-query-check.md) | 2026-11-23 | Studio marks a query's syntax and static errors as the user types by asking the server to explain it, behind an interface a WebAssembly parser can take over later |
| [`login-tokens`](login-tokens.md) | 2026-11-23 | Clients ask for a login token with `CreateToken` (protocol 1.9) and log in again with the `TOKEN` login, sharing the HTTP API's tokens; Studio keeps one per tab so a reload stays logged in |
| [`macos-apple-silicon-only`](macos-apple-silicon-only.md) | 2026-11-30 | Releases build one macOS binary, for Apple silicon; the Intel build is dropped, here and for Studio's desktop app |
| [`medieval-latin-rules`](medieval-latin-rules.md) | 2026-11-20 | Medieval Latin spelling rules are on for Latin text by default, switchable per collection |
| [`memory-allocator`](memory-allocator.md) | 2026-11-21 | The `urdr` server binary uses mimalloc instead of the system allocator |
| [`module-imports`](module-imports.md) | 2026-11-25 | A stored library module loads only if everyone who may change it holds all of the caller's privileges; relative locations in a query use its `declare base-uri`, then its context document; plans that import modules are kept, checked against module stamps |
| [`mysql-baseline`](mysql-baseline.md) | 2026-11-21 | MySQL is a relational speed reference: entry rows plus a folded lemma table, with XML parsing counted in its load |
| [`npm-trusted-publishing`](npm-trusted-publishing.md) | 2026-12-31 | Publishing a GitHub release publishes its tested npm package to npm at once, through npm's trusted publishing, with no stored token |
| [`offline-transform`](offline-transform.md) | 2026-11-26 | Studio runs stylesheets offline with the engine's own XSLT processor, in the validators' WebAssembly module; hosts share `urdr_xslt::host`; the module stays within its budget (3.5 MiB since 29 Nov 2026) |
| [`offline-validation`](offline-validation.md) | 2026-11-24 | Studio validates documents without a server by running Urdr's own validators compiled to WebAssembly (`urdr-validate-wasm`), sharing the server's checking rules from `urdr_xml_validate::check` |
| [`one-root`](one-root.md) | 2026-12-29 | An update query that would leave a stored document without exactly one root element is refused with `urdr:DOC0001` |
| [`online-compaction`](online-compaction.md) | 2026-12-23 | A compaction copies the database a piece at a time while requests go on, adds what they change, and replaces the files at a quiet moment; it gives up after 10 minutes without one |
| [`output-precedence`](output-precedence.md) | 2026-11-21 | Server results follow the query's output declarations unless the request sets a method or parameter explicitly |
| [`own-privileges`](own-privileges.md) | 2026-11-21 | Any user may read their own roles and grants with `ShowPrivileges`, so clients offer only what they may do |
| [`own-xml-tokenizer`](own-xml-tokenizer.md) | 2026-11-27 | Documents are tokenized by our own safe-Rust tokenizer (SIMD search through `memchr`), which gives exactly what `quick-xml` gave; since 26 Dec 2026 streams too |
| [`page-cache-size`](page-cache-size.md) | 2026-11-20 | Each database caches up to 1 GiB of pages by default, configurable per server |
| [`page-check-once`](page-check-once.md) | 2026-11-25 | A B+tree page is checked in full once for each version of its bytes, remembered by a mark in the buffer manager that every change clears, instead of on every access |
| [`parallel-builds`](parallel-builds.md) | 2026-11-21 | Bulk loads and index builds may use several CPU cores: helper threads do work that needs no storage, and the database thread applies their results in document order, so what is stored is the same |
| [`edit-reads`](edit-reads.md) | 2026-12-29 | An update query whose nodes an index finds reads only those nodes, the elements above them and their neighbours; the indexes say when they need more of the document |
| [`partial-reads`](partial-reads.md) | 2026-11-20 | Documents read only for index hits are read in part when the query, with the functions it declares, provably looks only inside the hits |
| [`partial-writes`](partial-writes.md) | 2026-12-29 | An edit writes only the chunks and index entries it changes; what changed is found by comparing the two versions, so nothing but the comparison decides it, and lists and chunks may be cut anywhere |
| [`path-index-lists`](path-index-lists.md) | 2026-11-20 | Path index entries are lists per path and document |
| [`prefix-early-stop`](prefix-early-stop.md) | 2026-11-21 | Top-N prefix lookups stop reading the value index once nothing later can come first; values that would break that are filed apart (entry layout 4) |
| [`preview-page`](preview-page.md) | 2026-11-26 | Studio shows a stylesheet's HTML output in a preview page with its own policy, loading web styles, images and fonts, and running the page's own scripts only when the user allows it for that preview; Studio's policy stays as it is; the preview refreshes as the stylesheet or its source changes |
| [`production-limits-profile`](production-limits-profile.md) | 2026-11-24 | The binary keeps its limits; the production guide recommends a profile, 32 queries at 1 GiB on 8 cores, 1-minute queries |
| [`qt3-references`](qt3-references.md) | 2026-11-21 | BaseX and eXist-db run QT3 weekly through Urdr's runner and grader, charted per area next to Urdr |
| [`query-cores`](query-cores.md) | 2026-11-27 | The turns of a loop that do not depend on each other may run on several threads, in safe Rust, with a cap for a query and for a server; trees are numbered by their place and messages replayed in order, so one core and four give the same; values computed once each have their own lock |
| [`query-memory-budget`](query-memory-budget.md) | 2026-11-28 | Parsed XML trees count against `query_memory` at their real size; all queries share `query_memory_total` (half the machine's memory by default) and fail with the retryable `urdr:LIMT0005` when it is used up; `query_memory` defaults to 2 GiB |
| [`query-schema-import`](query-schema-import.md) | 2026-11-23 | Server queries import XML Schemas by their `at` locations, read with the caller's rights as validation does, never agreeing to plain http; compiled schemas are cached server-wide by content |
| [`range-index-removal`](range-index-removal.md) | 2026-11-20 | Range index entries are found again by recomputing, checked by a count and checksum |
| [`read-on-threads`](read-on-threads.md) | 2026-11-28 | The server reads a large file, fetched document or transformation source in parts on several threads, counted under the query's cores and the server's helper threads |
| [`release-sboms`](release-sboms.md) | 2026-11-29 | Every release carries CycloneDX SBOMs of the server, the npm package and Studio; workflows name other repositories' actions by commit hash |
| [`release-versioning`](release-versioning.md) | 2026-11-24 | Releases stay 0.x with no stability promise for the protocol, data format or APIs until 1.0 says what is frozen |
| [`release-windows-later`](release-windows-later.md) | 2026-11-24 | A Windows build or test failure does not stop a release; the Windows binary is added later with the Release (Windows) workflow |
| [`result-documents-in-try`](result-documents-in-try.md) | 2026-11-26 | A result document finished inside `xsl:try` stays when a later error is caught; its URI stays taken, and a second one with that URI is `XTDE1490` where its instruction stands |
| [`rust-toolchain-pin`](rust-toolchain-pin.md) | 2026-11-24 | The Rust release is pinned in `rust-toolchain.toml` and moved on purpose; the minimum supported Rust rises from 1.88 to 1.95, and the MSRV job really builds with it |
| [`schema-languages`](schema-languages.md) | 2026-11-21 | The schema track covers XSD 1.1, RELAX NG, Schematron and DTD validation, behind one validation entry point |
| [`schema-sources`](schema-sources.md) | 2026-11-21 | Schemas are stored in a database or fetched over HTTPS from sites an admin lists, and cached there |
| [`schema-types-in-memory`](schema-types-in-memory.md) | 2026-11-21 | Schema type annotations exist only in memory; stored documents stay untyped and the on-disk format does not change |
| [`schematron-validity`](schematron-validity.md) | 2026-11-23 | A Schematron failed assert or fired report makes a document invalid unless its role is a warning or info |
| [`schematron-variables`](schematron-variables.md) | 2026-11-23 | Schematron variables of the schema, phase and patterns are global, as in SchXslt |
| [`schematron-xslt-parts`](schematron-xslt-parts.md) | 2026-11-21 | Schematron runs on the XPath evaluator; its XSLT-only parts come with the XSLT track |
| [`security-policy`](security-policy.md) | 2026-11-29 | `SECURITY.md` takes private reports through GitHub, answers within 7 days and discloses with the fix or after 90 days; the latest 0.x line gets security patch releases; fixed flaws that reached a release get GitHub Security Advisories |
| [`sent-source-base-uri`](sent-source-base-uri.md) | 2026-11-26 | `document()` raises `XTDE1162` for a relative reference in a node without a base URI; a source sent without a place has the stylesheet's base URI and no document URI |
| [`server-limits`](server-limits.md) | 2026-11-23 | The server caps query time (5 min), queries running at once (2 per core), connections (512, 64 per address), requests in flight (64 per connection) and unfinished uploads (512 MiB per connection, 60 s between pieces); all in `urdr.toml` |
| [`server-log`](server-log.md) | 2026-11-21 | The server keeps its newest 10,000 logins and requests in memory, and in a file if asked; administrators read them with `ReadServerLog` |
| [`server-metrics`](server-metrics.md) | 2026-11-22 | The server counts requests, connections and database sizes; Prometheus reads them from an opt-in plain-HTTP listener |
| [`server-settings`](server-settings.md) | 2026-11-23 | Administrators read the server's settings, read-only, through a protocol request; the shell, Rust client and Studio show them, never secrets |
| [`source-element-content`](source-element-content.md) | 2026-11-26 | Documents parsed as stylesheet inputs leave out whitespace in elements a DTD declares with element content; stored documents keep it. `xsl:supports-streaming` answers `yes` |
| [`static-expressions-transform`](static-expressions-transform.md) | 2026-11-26 | `fn:transform` works in a stylesheet's static expressions, run by the host's processor within the request's limits; such a stylesheet is not kept in the compile cache |
| [`static-typing`](static-typing.md) | 2026-11-21 | Every query gets sure-fail type checks; strict static typing (the QT3 `staticTyping` feature) applies when a query asks for it |
| [`stored-modules`](stored-modules.md) | 2026-11-23 | `import module` on the server loads library modules stored in a database, with `read` on them, re-analysed when they change |
| [`strip-space-read-documents`](strip-space-read-documents.md) | 2026-11-26 | In the server and the offline transformer, documents a stylesheet reads with `doc()`, `document()` and `collection()` follow its `xsl:strip-space`, as the source does; stored documents stay as they are and a stripped copy is built for the run |
| [`studio-backends`](studio-backends.md) | 2026-11-23 | Studio talks only to Urdr, keeping its server calls in one layer so another backend stays possible |
| [`studio-boundary`](studio-boundary.md) | 2026-11-24 | A pull request that changes Studio must not change `crates/` or `spec/` unless the maintainer labels it; Studio moves to its own repository later, not now |
| [`studio-client`](studio-client.md) | 2026-11-21 | Urðr Studio is a TypeScript web app on `@urdr/client` over WebSocket, with CodeMirror |
| [`studio-design`](studio-design.md) | 2026-11-21 | Studio follows the design language in `docs/studio/design.md`: flat, phthalo and copper, inset panels |
| [`studio-design-mode`](studio-design-mode.md) | 2026-11-24 | `npm run design` opens Studio logged in to a stand-in server with sample data in the page, so its look can be worked on without Rust, a server or Docker |
| [`studio-docker-layer`](studio-docker-layer.md) | 2026-11-24 | `Dockerfile.studio` puts a Studio built from the checkout on an existing server image, any published tag (`latest` by default), so trying Studio in Docker needs no Rust |
| [`studio-e2e-scope`](studio-e2e-scope.md) | 2026-11-26 | Studio's browser tests run on merges to main that change Studio, the client, the protocol or the server crates, and on demand; never on ordinary pull request pushes |
| [`studio-export`](studio-export.md) | 2026-11-28 | Studio exports a database or collection as `urdr export` does, into a folder where the browser can open one, else as a zip of up to 4 GB |
| [`studio-history`](studio-history.md) | 2026-11-23 | Studio keeps its page, Browse's place and the guide page in the address's hash, so Back and Forward move through Studio and an address reopens its place after the login |
| [`studio-home`](studio-home.md) | 2026-11-24 | Studio's Home is one launchpad that works without a server and adds a Server band, database sizes and backups and the server log when logged in; read on open and with Refresh, never polled |
| [`studio-modes`](studio-modes.md) | 2026-11-25 | Studio has Edit and Manage views; Edit hides Logs, Settings › Server and the server's numbers; anyone who manages something switches in the title bar, others are always in Edit |
| [`studio-repository`](studio-repository.md) | 2026-11-30 | Studio moves to urdr-db/studio, pins this repository as a submodule, has its own versions, and the image takes the Studio release named in `studio.lock` |
| [`studio-start`](studio-start.md) | 2026-11-25 | Studio's start screen fills the window with the ink, with one panel over it: the login, and in the offline and desktop apps the latest projects, turning to the login when asked, and nothing about databases shown until connected |
| [`studio-projects`](studio-projects.md) | 2026-11-23 | Studio keeps users' own files in projects in the browser or a disk folder, apart from the database; saving to the database is an ordinary checked store |
| [`studio-serving`](studio-serving.md) | 2026-11-21 | The server serves a built Studio under `/studio/` from a folder named in its configuration |
| [`studio-settings`](studio-settings.md) | 2026-11-24 | Studio's Admin becomes Settings: My account, Studio preferences, and users and roles in a side panel with an access table; recent sign-ins for admins only |
| [`studio-transform-check`](studio-transform-check.md) | 2026-11-22 | Studio runs XSLT in stylesheet tabs of the workbench and checks stored documents against their schema from Browse, one `Validate` per document |
| [`stylesheet-cache`](stylesheet-cache.md) | 2026-11-23 | The engine keeps up to 64 compiled XSLT stylesheets, known by the digests of their texts; each run still reads every module with the caller's permissions |
| [`stylesheet-packages`](stylesheet-packages.md) | 2026-11-23 | `xsl:use-package` finds packages in the `packages/` collection of the stylesheet's database, the highest matching version first |
| [`stylesheet-query-modules`](stylesheet-query-modules.md) | 2026-11-26 | A stylesheet the server runs loads stored XQuery modules with `fn:load-xquery-module`, with the permission and trust rules of queries; relative hints resolve against the stylesheet |
| [`tests-against-the-standard`](tests-against-the-standard.md) | 2026-11-28 | A conformance test is matched only where the specification allows its answer; a test that expects what the specification rules out stays failing and is listed |
| [`tls-library`](tls-library.md) | 2026-12-25 | TLS uses `aws-lc-rs` instead of `ring`, which has no post-quantum key exchange; clients without one still connect |
| [`tool-parity`](tool-parity.md) | 2026-11-23 | A package that adds a protocol request also adds the shell command and the `urdr-client` method, tested; Studio and TypeScript alone are not done |
| [`tool-parity-check`](tool-parity-check.md) | 2026-11-25 | Every protocol field is listed with, for each tool, yes, n/a or gap; `cargo xtask check-parity` fails a pull request that adds a field without its line |
| [`transform-request`](transform-request.md) | 2026-11-22 | Stylesheets run through a `Transform` request on every interface; the principal result and every `xsl:result-document` come back, nothing is stored |
| [`try-without-rollback`](try-without-rollback.md) | 2026-11-28 | `xsl:try` with `rollback-output="no"` in final output state cannot catch an error once an instruction of its body has delivered output: the error is `XTDE3530` |
| [`type-annotations`](type-annotations.md) | 2026-11-21 | A validated node links to its type itself, through a small `SchemaType` trait in `urdr-xdm` |
| [`unlogged-copies`](unlogged-copies.md) | 2026-11-21 | Compaction and backup copies are built page by page, unlogged, and checkpointed before use |
| [`unparsed-entity-functions`](unparsed-entity-functions.md) | 2026-11-24 | XSLT's unparsed-entity functions run on the public engine functions `urdr:unparsed-entity-uri` and `urdr:unparsed-entity-public-id`, which read the entities the in-memory tree keeps |
| [`user-guide`](user-guide.md) | 2026-11-20 | User docs live in `docs/guide/` as plain Markdown, refreshed daily |
| [`user-type-values`](user-type-values.md) | 2026-11-21 | An atomic value links to its schema-defined type by a small number into a process-wide list, beside its built-in type |
| [`validate-host-schemas`](validate-host-schemas.md) | 2026-11-25 | XQuery `validate` falls back to the schemas the host has loaded for a node no in-scope schema declares; names in the query still need `import schema` |
| [`validate-request`](validate-request.md) | 2026-11-21 | Clients check a text against its schema without storing it with `Validate` (protocol 1.1); issues name their node by path |
| [`validation-functions`](validation-functions.md) | 2026-11-21 | Queries run RELAX NG, Schematron and DTD validation with Urdr functions in `urn:urdr:validate` |
| [`values-per-thread`](values-per-thread.md) | 2026-11-27 | A value of the data model is counted by the thread that works with it and takes a second form to cross threads, because shared counts made four threads slower than one; the engine's default of four cores waits for it |
| [`value-index-lists`](value-index-lists.md) | 2026-11-20 | Value index entries are shared per path, folded value and document |
| [`websocket-origin`](websocket-origin.md) | 2026-11-21 | The server refuses WebSocket upgrades from browser pages of origins other than its own and those listed |
| [`write-lock-copies`](write-lock-copies.md) | 2026-11-25 | A transaction's write locks keep copying every key for now (deferred "D3 B"); replaced by `hashed-write-locks` |
| [`xinclude-not-offered`](xinclude-not-offered.md) | 2026-11-28 | XInclude is not processed; the one test that asks for it expects the Xerces parser's base URIs, which XInclude 1.0 rules out |
| [`xml-export`](xml-export.md) | 2026-11-28 | `urdr export` writes a database or a collection as plain files, read at one moment in a transaction (`ListCollection.transaction`, protocol 1.18), with a manifest that maps escaped file names back; no users or grants |
| [`xml-to-json`](xml-to-json.md) | 2026-11-20 | A direct XML-to-JSON mapping with no XML strings |
| [`xqft-resources`](xqft-resources.md) | 2026-11-24 | Full Text thesauri and stop-word lists named by URI are documents stored in a database, found as `fn:doc` finds them |
| [`xqft-scoring`](xqft-scoring.md) | 2026-11-24 | The Full Text suite score never counts unsupported-feature errors (`FTST0001`–`0015`) as passes |
| [`unit-numbers`](unit-numbers.md) | 2026-12-29 | A full-text unit keeps its number, with room between any two for new ones, so an edit changes only the postings of its own units |
| [`update-revalidation`](update-revalidation.md) | 2026-11-25 | `declare revalidation strict` and `lax` revalidate changed in-memory trees, which keep the new types; stored documents are checked before they are saved and stay untyped |
| [`validate-idrefs`](validate-idrefs.md) | 2026-11-25 | `validate` and update revalidation check that IDREFs name IDs only when they validate a document, as XSLT does; an element validated alone may refer outside it |
| [`xsd-version`](xsd-version.md) | 2026-11-21 | The validator follows XSD 1.1 in full from the start, with XPath in schemas run through a trait the engine implements |
| [`xsl-evaluate`](xsl-evaluate.md) | 2026-11-24 | `xsl:evaluate` compiles its target expression while the stylesheet runs, through the engine function `xpath:evaluate` in `urn:urdr:xpath`, which queries may call too |
| [`xsl-number-exact-integers`](xsl-number-exact-integers.md) | 2026-11-26 | `xsl:number` takes an `xs:integer` value as it is and rounds an `xs:decimal` as a decimal, so numbers past 2^53 keep their digits, where the specification converts through a double |
| [`xslt-shared-engine`](xslt-shared-engine.md) | 2026-11-21 | Stylesheets compile into the query tree XQuery uses and run on the shared analyzer, planner and evaluator |
| [`xslt-streaming-executor`](xslt-streaming-executor.md) | 2026-11-25 | Transformations that start in a streamable mode run in a separate executor over parser events, with template rules still run on the shared engine; it updates `xslt-shared-engine` |
| [`xslt-test-line-ends`](xslt-test-line-ends.md) | 2026-11-24 | The XSLT runner turns CRLF into LF in expected serialization files before comparing |
