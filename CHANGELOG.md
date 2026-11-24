# Changelog

Unreleased changes live as fragments in `changelog.d/` until the next release (see `changelog.d/README.md`).

<!-- releases below -->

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

