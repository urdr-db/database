# Track: XSLT 3.0

XSLT turns stored XML into other XML, HTML or text. DH projects use it to publish editions (TEI to HTML), to render dictionary entries for a web page, and to convert between encodings. Urdr runs stylesheets inside the database, next to the data, so a page is one request instead of "query, download, transform".

## Design decisions

| ID | Question | Status |
| --- | --- | --- |
| X-D1 | Which stylesheet versions run | Decided (decision 69): XSLT 3.0 with the backwards compatibility feature, so 1.0 and 2.0 stylesheets run unchanged |
| X-D2 | When the track starts | Decided (decision 70): when the query engine passes its Phase 1 gate (80% of applicable XP31 and XQ31 tests) |

Settled earlier and binding here: XSLT is built natively in Rust from Phase 2 (decision 9), sharing the XPath parser, analyzer, planner and evaluator with XQuery (invariant 11); non-streaming first, streaming last. Embedding an existing processor such as Saxon was ruled out because it would bring a Java or C++ runtime, two expression engines that disagree in corner cases, and licensing limits on the 3.0 features.

## Scope

- Everything an XSLT 3.0 basic processor offers, plus the optional features "higher-order functions", "serialization" and "dynamic evaluation" (`xsl:evaluate`, decision `xsl-evaluate`); `fn:transform` from XQuery; `xsl:result-document` writing to collections; stylesheet packages (`xsl:package`, `xsl:use-package`).
- Stylesheets stored in the database and compiled once, cached per version.
- A run API on every interface: the wire protocol, the HTTP API (`/v1/transform`) and the TypeScript client.
- **Later:** streaming (`xsl:stream`, `xsl:source-document streamable`) in its own package at the end of the track; schema-aware XSLT only with Phase 2 validation. Once `xsl:key` and `xsl:function` exist, Schematron's XSLT query bindings use them (decision `schematron-xslt-parts`).

## Packages

### X-00 Test-suite runner
- **Crate:** `urdr-qt3-runner` (test layer).
- **Do:** a fetch script for `w3c/xslt30-test` at a pinned commit, a catalog reader, a runner that grades transformations and writes the same reports as QT3, with the QT3 holdout rule; see `docs/testing/xslt30.md`.
- **Done when:** the whole catalog loads, and a stub run covers every test case without a harness error.

### X-01 Stylesheet parser and static analysis
- **Crate:** `urdr-xslt`. **Phase 2.**
- **Do:** read stylesheets with `urdr-xml-parse`; build a stylesheet tree with spans; parse every XPath expression and attribute value template with `urdr-xq-syntax`; static errors with W3C codes (`XTSE…`); `use-when`, shadow attributes, imports and includes with precedence; version handling per decision 69: `version="1.0"` stylesheets and `[xsl:]version` regions run with XSLT 1.0 backwards-compatible behaviour, 2.0 stylesheets run under 3.0 rules.
- **Done when:** every stylesheet in the W3C XSLT 3.0 test suite either compiles or fails with its expected static error.
- **Status:** modules are read with static processing, imports and includes; every element, attribute and expression is checked; checks across declarations (`urdr_xslt::analyze`) cover duplicate names, references to templates, attribute sets, character maps and declared modes, conflicting `xsl:mode`, `xsl:output` and `xsl:decimal-format` declarations, and `xsl:iterate` tail positions. 482 tests pass compile-only (`docs/testing/xslt30.md`); 75 rarer static errors remain.

### X-02 Template engine
- **Crate:** `urdr-xslt`. **Depends on:** X-01, P1-03, P1-05. **Phase 2.**
- **Do:** template rules and modes, priorities and conflict handling, `apply-templates`, `call-template`, `next-match`, `apply-imports`, variables and parameters (including tunnel), sorting, grouping (`for-each-group`), numbering (`xsl:number`), keys, `xsl:iterate`, `xsl:try`, maps and arrays, output through `urdr-xml-serialize` with every `xsl:output` setting.
- **Done when:** the W3C XSLT 3.0 suite passes at 70%+ of applicable non-streaming tests on a visible and holdout split like QT3; the TEI Consortium stylesheets turn the sermon fixture into HTML that matches a reference output; the suite's backwards-compatibility tests pass at 90%+ and a set of XSLT 1.0 stylesheets from DH projects gives the same output as a 1.0 reference processor.
- **Status:** part 1 runs stylesheets (`urdr_xslt::transform`): the stylesheet becomes an XQuery module (templates and modes become functions, decision `xslt-shared-engine`) and runs on the shared engine, 1.0 stylesheets with XPath 1.0 compatibility. Template rules, modes, built-in rules, `next-match`, `apply-imports`, tunnel parameters, sorting, `for-each-group`, keys, attribute sets, `xsl:number`, `xsl:iterate`, `xsl:analyze-string`, `xsl:try`, maps, `xsl:result-document` and source whitespace stripping work. Part 2 adds output definitions: `xsl:output`, character maps and the serialization attributes of `xsl:result-document` become `urdr-xml-serialize` parameters, with the default `html` method and `build-tree`. Part 3 adds the remaining instructions: `xsl:on-empty`, `xsl:on-non-empty`, `xsl:where-populated`, `xsl:fork`, `xsl:assert`, `xsl:message` (sent to a `TraceSink` the caller gives, so a host decides where messages go), `xsl:merge` with computed sort orders and collations, `xsl:source-document` without streaming, text value templates in `xsl:text`, accumulators (`accumulator-before`, `accumulator-after`), the namespace axis, initial functions and parameters of the initial mode or template. `xsl:evaluate` came with X-04 (decision `xsl-evaluate`), and so did schema-aware XSLT, now that Phase 2 validation exists: `xsl:import-schema`, the `validation` and `type` attributes, typed patterns and typed modes (`docs/xslt.md#schema-awareness`). Still to come: accumulators applied by streamed `xsl:merge` sources. Suite figures are in `docs/testing/xslt30.md`.

### X-03 Running stylesheets in the database
- **Crates:** `urdr-engine`, `urdr-server`, `urdr-http-api`, `clients/typescript`. **Depends on:** X-02.
- **Do:** store and compile stylesheets; `fn:transform`; run a stylesheet over a stored document or query result from every interface; `xsl:result-document` into collections inside the caller's transaction and permissions; time and memory limits as for queries.
- **Done when:** the shared scenario suite renders a dictionary entry to HTML through the TypeScript client, the HTTP API and the shell; a stylesheet without write permission cannot write a result document.
- **Status:** part 1 runs stored or sent stylesheets over stored or sent documents from every interface (decision `transform-request`): `Session::transform`, the `Transform` request of protocol 1.1, `POST /v1/transform`, `\transform` and `\transform-save` in the shell, and `transform` in the Rust and TypeScript clients. Imports and `fn:doc` resolve in the database with the caller's permissions; `xsl:result-document` results come back to the caller instead of being stored (Martin's choice). Part 2 adds `fn:transform` in queries (decision `fn-transform`): the stylesheet and the documents it names are read from the databases when the call runs, with the caller's permissions and the query's limits. Studio runs stylesheets in stylesheet tabs (ST-10). Part 3 keeps compiled stylesheets (`urdr_xslt::StylesheetCache`, decision `stylesheet-cache`): up to 64, known by the digests of their texts, used by the `Transform` request and `fn:transform`.

### X-04 Packages and conformance tail
- **Crate:** `urdr-xslt`. **Depends on:** X-02. **Phase 2 to 3.**
- **Do:** `xsl:package`, `xsl:use-package`, visibility and overrides; the remaining non-streaming features.
- **Done when:** the XSLT 3.0 suite passes at 90%+ of applicable non-streaming tests, and the holdout within 3 points of it.
- **Status:** part 1 adds packages to `urdr-xslt` (`xsl:package`, `xsl:use-package` with version ranges, `xsl:expose`, `xsl:accept`, `xsl:override` with `xsl:original`, abstract components). A host gives packages through `CompileOptions::packages`, a `PackageLoader`; a used package is compiled on its own and linked into the using one, its hidden components renamed (module `package`). Part 3 lets stylesheets in the server use them: `xsl:use-package` finds packages in the `packages` collection of the stylesheet's database (decision `stylesheet-packages`), for the `Transform` request and `fn:transform`. Part 2 closes most of the conformance tail: decimal formats, namespace aliases, `system-property()` and the other system functions called with computed names, casts to `xs:QName` with the stylesheet's namespaces, the default collation in sorting, grouping, keys, merging and functions, `on-multiple-match="fail"`, unions in path patterns, the static checks on keys, `xsl:strip-space` and declared modes, and XSLT error codes where the engine raised XQuery ones. The suite passes about 90% of applicable non-streaming tests (7,335 of 8,124 without `unicode-90`); the XSLT 3.0 report job in CI measures the holdout against the visible set (`docs/testing/xslt30.md#reports-in-ci`). Its first run (23 November 2026, whole suite with `unicode-90`) gave 90.33% on the visible set (6,640 of 7,351) and 90.17% on the holdout (697 of 773), 0.16 points apart, which meets the X-04 target.

### X-05 Streaming
- **Crate:** `urdr-xslt`. **Depends on:** X-04. **Phase 3.**
- **Do:** streamability analysis and streamed evaluation over the node store, so a multi-gigabyte document transforms in bounded memory.
- **Done when:** the streaming tests of the suite pass at 80%+; a 1 GB document transforms with under 200 MB of memory.
