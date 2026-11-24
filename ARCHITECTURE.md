# Urdr architecture

This file is the contract every contributor, human or agent, works within. Changes to it need the maintainer's review.

Urdr is a single-node, XML-only database with ACID transactions on a custom MVCC storage engine. It is queried with XPath 3.1, XQuery 3.1 (4.0 later) and XSLT 3.0, and returns results as XML or JSON. It ships as a server binary (`urdr`) and as an embeddable library (`urdr-engine`, API unstable until 1.0).

The full plan, including the reasoning behind each decision, lives in the project's development plan document. This file keeps only what code must obey.

## Layers

The workspace is split into layers. A crate may depend only on crates in its own or a lower layer. Crates in the `test` layer may depend on anything. `layers.txt` is the source of truth and `cargo xtask check-layers` enforces it in CI.

| Layer | Crates | Responsibility |
| --- | --- | --- |
| 1. Foundations | `urdr-xdm`, `urdr-xsd-types`, `urdr-xsd-regex`, `urdr-collation` | Data model, atomic types, regex dialect, collations |
| 2. XML I/O | `urdr-xml-parse`, `urdr-xml-serialize`, `urdr-xml-validate`, `urdr-fulltext-core` | Parsing, Serialization 3.1, validation, full-text analysis and matching |
| 3. Storage | `urdr-storage-api`, `urdr-storage-mem`, `urdr-storage-page`, `urdr-wal`, `urdr-bufmgr`, `urdr-io` | Pages, log, buffer manager, platform I/O |
| 4. Data services | `urdr-txn`, `urdr-nodestore`, `urdr-index`, `urdr-index-vector`, `urdr-fulltext`, `urdr-catalog` | MVCC, node encoding, indexes, metadata |
| 5. Languages | `urdr-xq-syntax`, `urdr-xq-analyze`, `urdr-xq-plan`, `urdr-xq-exec`, `urdr-xq-functions`, `urdr-xq-update`, `urdr-xslt` | XPath, XQuery, Update, XSLT |
| 6. Engine | `urdr-engine`, `urdr-security`, `urdr-validate-wasm` | Embeddable API, auth, roles, sandbox; the validators for the browser |
| 7. Interfaces | `urdr-protocol`, `urdr-server`, `urdr-http-api`, `urdr-shell` | Wire protocol, server, HTTP API, shell |
| 8. Tooling | `urdr-xq-lsp`, `urdr-xq-fmt`, `urdr-xq-test` | Language server, formatter, test runner |
| test | `urdr-qt3-runner`, `urdr-sim`, `urdr-crashtest`, `urdr-bench`, `urdr-difftest` | Conformance, simulation, crash, benchmarks, differential tests |

## Invariants

These hold at all times. A change that would break one is out of scope for a work package and must be raised with the maintainer.

### Storage and durability
1. A transaction reported as committed survives process crash, power loss and torn page writes on Linux, macOS and Windows.
2. Every page carries a checksum and the on-disk format version. A page that fails its checksum is never returned as valid data.
3. The on-disk format changes only with a version bump, an upgrade path and a compatibility test.
4. All file I/O goes through `urdr-io`. No other crate opens database files.
5. Storage, WAL and buffer manager code is deterministic under the simulation harness (`urdr-sim`): time, randomness, I/O and thread scheduling come from injectable sources.

### Data model
6. Node IDs are stable ORDPATH-style identifiers. They never change for the life of a node, and comparing two IDs gives document order.
7. Stored documents are XML. JSON is an output format and an in-memory value type, never a stored document type. Binary resources are opaque blobs.

### Transactions
8. Default isolation is snapshot isolation. Serializable (SSI) is opt-in per transaction.
9. Indexes are updated in the same transaction as the data they index. One exception: a bulk import may defer a collection's value index (decision `bulk-import`). A deferred index is never read for that collection, and is built in one step from the documents when the import ends or the database next opens.
10. Readers never block writers and writers never block readers.

### Query languages
11. One parser, analyzer and runtime serve every language version. Each grammar rule and function is tagged with the version it first appears in. A query sees only features of its declared (or default) version. Old queries never change meaning.
12. Optional features (schema awareness, Update, Full Text, higher-order functions, XSLT) are named as in QT3 and reported in the protocol handshake.
13. Errors use W3C error codes (`err:XPST0003` and so on) and carry source spans.

### Security
14. Permission checks happen in the storage access path. No module, function or interface can read or write data without them.
15. Capabilities that leave the database (file system, network, process) are off by default and granted per role.
16. External entities are not resolved by default; entity expansion, nesting depth and attribute counts are limited.

### Code
17. `unsafe` is allowed only in crates marked `unsafe` in `layers.txt` (`urdr-storage-page`, `urdr-bufmgr`, `urdr-io`, and `urdr-validate-wasm` for the export glue `wasm-bindgen` generates, with no unsafe blocks of its own; decision `offline-validation`). Every `unsafe` block has a `// SAFETY:` comment and is covered by fuzz or simulation tests. All other crates use `#![forbid(unsafe_code)]`.
18. The server is MPL-2.0. Dependencies must be compatible: no GPL or AGPL crates. `deny.toml` holds the allowlist.
19. Library crates do not panic on bad input. They return errors. `unwrap` is for tests and proven-unreachable cases with a comment.
20. Public APIs of layer 6 and below are documented. `urdr-engine` is marked unstable until 1.0.

### Data fidelity
21. A stored document round-trips exactly: processing instructions (`xml-model`, `xml-stylesheet`), comments, `xsi:` attributes, namespace declarations and prefixes, and all whitespace in mixed content come back as stored. So do the markup choices made by hand: entity references stay named (`&eacute;` is not replaced by `é`), CDATA sections stay CDATA sections, and the document type declaration keeps its text (decision D16). Tests compare canonical XML, plus these three. Normalization (accent folding, whitespace collapsing, case) happens only in index keys and query functions, never in stored data.
22. Documents in different namespaces, including root elements in no namespace that reuse TEI element names, coexist in one database. Index rules match on namespace URI and local name.

## Versioned surfaces

| Surface | How it is versioned |
| --- | --- |
| Query languages | `xquery version` declaration or API option; per-feature version tags |
| Wire protocol (Ratatoskr) | Version negotiated in the handshake; additive changes only within a major version |
| HTTP API | Path prefix (`/v1`) |
| On-disk format | Version header in every file and page; `urdr upgrade` command |
| Crates | One shared workspace version; third-party versions pinned by `Cargo.lock` |

## Platforms

Linux, macOS and Windows are supported equally at 1.0. `urdr-io` has one backend per platform: io_uring on Linux, IOCP on Windows, a thread-pool backend on macOS, with direct I/O where available. Crash and simulation suites run on all three in CI.
