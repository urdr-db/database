# Decision log

Decisions taken during planning on 18 Nov 2026. The development plan document holds the options and pitfalls weighed for each.

| # | Decision | Choice |
| --- | --- | --- |
| 1 | Deployment | Single-node only; no sharding, replication or consensus |
| 2 | License | Server MPL-2.0; client libraries and protocol spec Apache-2.0 |
| 3 | Who builds it | AI coding agents, planned as test-gated work packages |
| 4 | Storage engine | Custom page store from day one; in-memory backend for tests |
| 5 | Product model | Modern database model (like MongoDB or MySQL), focused on XML; no eXist-db interface compatibility |
| 6 | Node identifiers | Stable ORDPATH-style IDs |
| 7 | Isolation | Snapshot by default, serializable opt-in |
| 8 | JSON | XML-only storage; JSON as output and in-memory values |
| 9 | XSLT 3.0 | Native, built from Phase 2 |
| 10 | Wire protocol | Custom binary framing over TLS, WebSocket for browsers |
| 11 | Embedding | Embeddable library, API unstable until 1.0; releases stay 0.x with no stability promise for anything yet (decision `release-versioning`) |
| 12 | XQuery version | 3.1 first, 4.0 from Phase 2 |
| 13 | Drivers | TypeScript only; other languages use the HTTP API |
| 14 | Developer tooling | Language server, formatter, XQuery test runner; no step debugger |
| 15 | AI features | Vector index in Phase 3; no MCP server |
| 16 | Platforms | Linux, macOS and Windows supported equally at 1.0 |
| 17 | Name | Urdr; wire protocol "Ratatoskr", security layer "Heimdall" |
| 18 | Protocol schema format | Protocol Buffers for Ratatoskr message bodies (prost + protox in Rust, protobuf-es in TypeScript); see `spec/protocol/schema-format.md` |
| 19 | Changelog | One fragment file per pull request in `changelog.d/`; `CHANGELOG.md` is assembled at release |
| 20 | Validation (XSD, RELAX NG, Schematron, DTD) | Phase 2, together with Update and XSLT |
| 21 | Lemmatization engine | Lemmatizer written in Rust with pluggable word lists (Czech and Latin first); no C++ dependency; dictionary data licenses checked per list. Lists chosen: UD Czech-CAC and Latin-LLCT, CC BY-SA (decision `lemma-lists`) |
| 22 | Lemmatization timing | Lemma search on dictionary headwords in Phase 2; lemmatized full-text search in Phase 3. Updated by decision `fulltext-scope-1-0`: lemmatized running text comes before a public 1.0, opt-in per index |
| 23 | Real test data | The Haller dictionary sample and the CC BY 4.0 *Sermo de die iudicii* edition are committed in `testdata/fixtures/` |
| 24 | Indexing default | Every element and attribute path indexed automatically (exact and accent-folded values), opt-out per collection; declared indexes for typed, composite and computed keys; target is to match the current MySQL site on its real queries |
| 25 | Node layout on disk | Documents stored as compact chunks of consecutive nodes in document order, with a per-document chunk directory; nodes keep stable ORDPATH IDs; one edit rewrites one chunk |
| 26 | MVCC version storage | Newest version of each record in place, older versions in an undo chain behind it; garbage collection removes versions no snapshot can see |
| 27 | Query evaluation | Lazy, pull-based iterator interpreter over a logical plan; compilation of hot paths only later, if benchmarks need it |
| 28 | Phase 1 build order | A thin end-to-end slice first (store a fixture and query it from TypeScript, surviving a restart), then widen each package |
| 29 | First administrator password | `URDR_ADMIN_PASSWORD` sets it when a database is initialized; without it the server generates a random password and writes it once to an owner-only file. Only the SCRAM credential is stored. See `docs/security/authentication.md` |
| 30 | Storing and fetching over the wire | Dedicated resource messages in Ratatoskr (frame types 48-56: create and drop databases and collections, store, retrieve and delete documents), not XQuery functions over `Execute`; large documents travel in pieces. See `spec/protocol/README.md` §4a |
| 31 | Minimum supported Rust version | Raised from 1.85 to 1.88 so that security fixes in dependencies (which began requiring 1.87 and 1.88) can be used; later 1.95 (decision `rust-toolchain-pin`) |
| 32 | Which documents a query searches | The client names one stored document per query (`Execute.context_database` and `context_path`), which becomes the initial context item with standard XPath meaning; multi-document search comes with `fn:collection` and `fn:doc` (built in P1-34: decisions `collection-uris` and `collection-reads`) |
| 33 | Node chunks larger than one B+tree entry | Stored as consecutive parts of about 1 KB in a B+tree, no chunk page type |
| 34 | MVCC bookkeeping storage | Purpose-built undo pages and a transaction status array (new page types behind a feature flag) |
| 35 | Reading stored documents in queries | `TreeSource` navigation stays synchronous; the node store opens a document asynchronously first |
| 36 | Threads for queries | Queries run on the storage core's thread; `TreeSource` may drop `Send + Sync` when lazy loading needs it |
| 37 | ORDPATH byte encoding | Byte-aligned, self-delimiting, order-preserving code per ordinal |
| 38 | Databases | One directory per database, each with its own page file and log |
| 39 | Database directory names | The database name, with capitals and characters other than `a`–`z`, `0`–`9`, `_`, `-` and inner `.` escaped as `%XX` |
| 40 | Storage failures on the wire | New non-fatal error `urdr:STOR0001` |
| 41 | Path and name index layout | One index entry per element and attribute, filed under its full path in a path summary; name lookups merge the paths ending in the name (no separate name index) |
| 42 | Path-value index keys | Every element and attribute is indexed by its string value; keys hold the first 200 bytes, and lookups re-check longer values in the document |
| 43 | Accent- and case-folded search keys | A plain, language-independent text fold (NFKD, case fold, drop non-spacing marks, a few extra Latin letters, NFC), not a collation key; versioned by `FOLD_VERSION`. See `docs/query/collations.md` |
| 45 | Query time limits | None by default; a client may set one per query (`timeout_ms`), which covers evaluation only. Updated by decision `server-limits`: the server now has a maximum of its own, 5 minutes by default, which a request can only shorten |
| 46 | Permission model | Users get roles; roles get grants: `read`, `write` or `manage` on a database or collection (covering sub-collections), and server-wide `create-database` and `manage-users` |
| 47 | Storing users, roles and grants | One owner-only file in `security/`, replaced through a temporary file and a rename |
| 48 | Managing users and grants | Ratatoskr messages (separate spec pull request), so every client and the shell can do it |
| 49 | Access to a new database | Its creator gets `manage` on it as a grant of their own, outside any role; dropping the database removes it |
| 50 | New passwords on the wire | The client sends a SCRAM credential (salt, iterations, StoredKey, ServerKey) derived from the password, so the server never sees a password; clients check the minimum length |
| 51 | Keys of declared indexes | Any XQuery expression, evaluated with the target node as context item and cast to the key type; the engine supplies the evaluator to the index layer through a `KeyEvaluator` interface; a failing expression refuses the store |
| 52 | Which old versions garbage collection keeps | Readers register their snapshot while reading; collection keeps what the oldest registered snapshot needs and runs at every checkpoint |
| 53 | Rust client | A crate of its own, `urdr-client`, used by the shell and by Rust programs and tests |
| 54 | Shell input | Anything typed is an XQuery query, run when a line ends with `;` outside brackets, strings, comments and prolog declarations; commands start with `\` (`\context`, `\store`, `\help`), like psql |
| 55 | Shell line editor | `rustyline`, for history, completion and multi-line input; BSL-1.0 (its Windows dependencies) joins the license allowlist |
| 56 | When queries use a range index | Only when the answer is exactly that of walking the document: the key type must be the type the comparison converts to (strings in codepoint order, doubles, dates, date-times, booleans), every key field must be constrained, and one comparison per field; a value that does not cast is skipped rather than raising an error |
| 57 | Index errors | New code `urdr:INDX0001` for an invalid index definition, and for a store refused because a key expression failed |
| 58 | How clients get a query plan | A flag on `Execute`: the server plans the query without running it and answers with the plan as one `xs:string` item; the text is for people, not for parsing |
| 59 | Query sandbox | Server grants `files`, `network` and `processes`, plus the folders, hosts and programs the server opens (`--allow-*` flags); both needed, both empty by default; the server's own files never reachable |
| 60 | WebSocket transport | Same TLS port, chosen by ALPN (`http/1.1` upgrades at `GET /ratatoskr`, subprotocol `ratatoskr.v1`); one binary message per frame, byte for byte as on TCP, anything else malformed; browsers log in with SCRAM without channel binding |
| 61 | How a lookup reads part of a document | `NodeStore::read_partial`: only the chunks holding the found nodes' subtrees and their ancestors (with attributes); the result is marked partial, and the planner uses it only when the query stays inside the found nodes, else reads the whole document |
| 62 | How often the server checkpoints | After a request once 256 MB were logged since the last checkpoint, and after 30 s idle when anything changed; lower thresholds multiply full-page images in the log |
| 63 | Browser build of the TypeScript client | A `browser` condition in the package `exports` (and `@urdr/client/browser`) pointing at an entry that loads no Node.js module, with `connectWebSocket`; plain ESM, no bundled single file |
| 64 | Query memory and result-size limits | Server-wide caps every query runs under, which a client cannot raise: `--max-query-memory` (1 GiB, counted roughly over the items the evaluator holds at once, `urdr:LIMT0001`; 2 GiB, with parsed trees at their real size and a budget for all queries, since decision `query-memory-budget`) and `--max-result-size` (256 MiB of serialized results, `urdr:LIMT0002`) |
| 65 | Bulk import | `urdr import` goes through a running server like the shell, with the user's permissions; `.xml` files of a folder tree, sub-folders as sub-collections, existing documents replaced, links not followed; `Session::import` does the same for embedders |
| 66 | Full-text index storage | Own inverted index in B+trees on the buffer manager, in the same transactions, log and version chains as the data; no Tantivy |
| 67 | Full-text query interface | Function API first (`ft:search`, `ft:score`, `ft:snippet` with a search-box query syntax); W3C XQuery Full Text in Phase 3 on the same index |
| 68 | Full-text timing | Basic search (terms, phrases, prefixes, folding, snippets: FT-01 to FT-03) in Phase 1; proximity, fuzzy, milestones and headword lemmas in Phase 2; W3C Full Text and lemmatized running text in Phase 3. Updated by decision `fulltext-scope-1-0`: FT-04 to FT-07 all come before a public 1.0 |
| 69 | XSLT versions | XSLT 3.0 with the backwards compatibility feature: 1.0 and 2.0 stylesheets run unchanged |
| 70 | XSLT start | The XSLT track starts once the query engine passes the Phase 1 conformance gate (80% of applicable XP31 and XQ31 tests) |
| 71 | How the log records page splits | One `BTREE_SPLIT` record describing the cut and the parent's new entries, with only the new page's bytes; recovery recomputes the cut. Pages are cut near the end when the new key follows every key on them, and logged bodies leave out runs of zero bytes |
| 72 | Configuration file | TOML, `urdr.toml` in the data directory or `--config FILE`; one setting per command-line flag, flags win and a list flag replaces the file's list; relative paths from the file's folder; unknown keys refused |
| 73 | Packaging | Release builds of `urdr`: Linux x86-64 static with musl, macOS (Apple silicon only since 0.5.3, decision `macos-apple-silicon-only`), Windows x86-64 with the C runtime linked in; a Docker image of the Linux binary on `distroless/static:nonroot`, pushed to GHCR; a pushed `v*` tag makes a draft GitHub release with the archives, checksums and the npm package, which the maintainer publishes by hand |
| 74 | Leaner path-value index | One entry per node, keyed by the folded value, with the exact value beside it when it differs; elements that only wrap other elements (whitespace-only own text) get a marker that every lookup on their path returns for re-checking, instead of their concatenated text. About 55% smaller on the test dictionary. Updates decision 42 |
| 75 | HTTP API | `/v1` on the server's TLS port beside the WebSocket path; HTTP Basic authentication over TLS, checked against the SCRAM credential, or a one-hour in-memory bearer token from `POST /v1/tokens`; built on axum |
| 76 | What `manage-users` may hand out | Only grants the manager holds, and roles whose every grant they hold; only administrators give the `admin` role. Changing another user's password or dropping them needs every privilege that user has |
| 77 | Compaction | `Database::compact_into` copies the newest committed records of every tree, in key order, into a new database in another directory, and the next open swaps it in, crash-safely through marker files; writes pause during the copy. Chosen over repacking inside the same file, which would not make the file smaller |
| 78 | Bookkeeping for settled records | A record every snapshot sees (all compacted records) is stored as a 1-byte header and its value instead of the full 17-byte version header; writers change, delete and undo it like any old commit. Chosen over leaving headers as they are (17 bytes per entry) and over dropping versioning for whole trees (would block later writes) |

Decisions after 78 are one file each in [`decisions/`](decisions/README.md), named by slug (decision `decision-files`).
