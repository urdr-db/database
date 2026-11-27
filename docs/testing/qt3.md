# QT3 conformance suite (`urdr-qt3-runner`)

The W3C QT3 suite ([w3c/qt3tests](https://github.com/w3c/qt3tests)) is the conformance gate for XPath and XQuery. It is about 60 MB and is never committed.

## Getting the suite

```sh
scripts/fetch-testdata.sh
```

This downloads the suite at the commit pinned in `crates/urdr-qt3-runner/qt3-commit.txt` into `testdata/qt3/` (ignored by git) and writes the commit to `testdata/qt3/.urdr-commit`. Running it again is a no-op until the pin changes. Set `URDR_QT3_DIR` to keep the suite elsewhere; the tests read the same variable.

## Tests that need the suite

Without the suite, tests that need it print `SKIPPED: QT3 suite not found …` and pass, so `cargo test --workspace` works on a fresh clone. CI fetches the suite and sets `URDR_REQUIRE_TESTDATA=1`, which turns a missing suite into a failure. Tests also fail if the fetched suite is at a different commit than the pin.

## Catalog reader

`Catalog::load(dir)` reads `catalog.xml` and every test-set file into plain Rust structs: test sets, test cases, environments (shared, per-set and inline), modules, dependencies and the full assertion tree of each expected result. Paths are resolved against the file that mentions them. The reader is strict: an unknown element is an error, so changes in the suite are noticed.

## Running the suite

```sh
cargo run --release -p urdr-qt3-runner --bin urdr-qt3 -- --spec XQ31 --out target/qt3-report
```

Options: `--spec` (`XQ31` default, or `XP31`, `XQ30`, ...), `--out` (report directory), `--suite` (suite directory), `--set PREFIX` (only test sets whose name starts with the prefix; repeatable), `--select` (below) and `--stub` (use the stub processor, which fails every applicable test).

Tests run on the Urdr query engine (`UrdrProcessor`, P1-03): the same parse, analyze, plan and evaluate steps a query sent to the server takes. Environment source documents are parsed into in-memory trees and cached; a source with a `uri` has that URI, resolved against the test's base, as its base and document URI; parameters are evaluated as XPath. Each query has 10 seconds and may hold 256 MB of collected values; a query over either limit fails that test (`urdr:TIME0001`, `urdr:LIMT0001`) instead of stalling the run or exhausting the CI runner's memory. The whole run has a budget, 15 minutes unless `--budget SECS` says otherwise: cases not run by then count as errors. Cases that take more than two seconds are named on stderr, except in a holdout run. The binary runs on a thread with a 512 MB stack, because deeply nested test queries recurse deeply.

The query of a test may use as many threads as a query sent to a server may when nobody set a number (decision `query-cores`): the machine's cores, at most four. `--cores N` sets another number, and `--cores 0` runs every test as it ran before a loop could use several threads. The parameters and expected results of the catalog, which the runner evaluates itself, always run on one thread. Every report names the number (`Cores: 4` or `Cores: off`; `run.cores` in the JSON).

The processor offers the optional language features `moduleImport`, `higherOrderFunctions`, `serialization` and `fn-load-xquery-module`, the list static analysis is tested with, and the environment features `infoset-dtd` (source documents keep DTD attribute defaults and ID/IDREF types), `simple-uca-fallback` and `advanced-uca-fallback` (UCA collations with their options), `non_unicode_codepoint_collation` (collations other than the codepoint collation) and `non_empty_sequence_collection` (a test environment's `<collection>` without a URI, or with `uri=""`, is the default collection), `namespace-axis`, `arbitraryPrecisionDecimal` (`xs:decimal` keeps every digit, and a double or float cast to it gives its exact value), `directory-as-collection-uri` (a collection URI naming a folder of the suite holds the XML documents in it, in name order), and `fn-transform-XSLT` and `fn-transform-XSLT30`: `fn:transform` runs on `urdr-xslt`, reading stylesheet modules from the suite's files and the environment's sources by their URIs. Tests that need another feature do not apply. Static typing and XPath 1.0 compatibility mode are chosen per test, like XML 1.1: a test that needs the `staticTyping` feature runs with `check_static_types`, a test that needs `xpath-1.0-compatibility` runs with `DynamicContext::xpath1_compatibility`, and a test that needs either absent runs without it. A test that needs XML 1.1 runs with it, as other processors' drivers do: the static and dynamic contexts get `xml11`, source documents that declare XML 1.1 are read as 1.1, and results are serialized as XML 1.1 unless the query sets `version`, so control characters such as U+0001 are written as character references (`K2-Serialization-7` and `-8`; XML 1.0 output cannot hold them, `SERE0006`); the other tests run with XML 1.0. Tests that need XML 1.0 before its fifth edition (`1.0:4-`) do not apply. A collection built by queries holds their results: each query runs as XPath 3.1 with the test's static base URI and can read the suite's files and the environment's resources. A test whose query uses something the engine cannot run yet (`urdr:NIMP0001`) fails as "not supported": it never counts as raising an error, so it cannot pass a test that expects any error.

An environment's schemas are read with `urdr_xml_validate::xsd::load_with`, with the documents they include or import read from the suite's files (never from outside the suite or the web), and its sources marked `validation="strict"` are validated against them, so queries see typed values (schema slice, SA-07 part 1). A `<schema>` without a file whose URI is the functions namespace (`http://www.w3.org/2005/xpath-functions`) is the schema for the XML form of JSON, which the catalog expects the driver to know; the runner reads the copy the suite ships, `fn/json-to-xml/schema-for-json.xsd`. Schemas and validated documents are cached like other documents, so a document keeps its node identity across tests. A schema the reader cannot read yet, a document the validator cannot validate (or finds invalid), and `lax` validation make the test "not supported". An XPath expression has the environment's schema as its in-scope schema definitions; an XQuery module has it only by importing it: `import schema` of the target namespace of one of its documents finds it (location hints are not followed), and so does an import of the functions namespace, which finds the schema for the XML form of JSON. No other namespace is found (`XQST0059`). The `validate` expression also finds the environment's schema without an import, as schemas the host has loaded (`DynamicContext::validation_schemas`, decision `validate-host-schemas`), which brings in `validate-as-107`. Library modules, including those `fn:load-xquery-module` loads, import schemas the same way. The processor offers the features `schemaImport`, `schemaValidation` and `typedData` (SA-07); turning them on took the XQ31 run from 30,645 to 31,396 passing tests, about 92% of the 820 tests they brought in.

An environment's collations are added to the static context, and the one marked `default` becomes the query's default collation (`StaticContext::default_collation`), which matters most for XPath, where a query has no prolog to declare one. The suite's `caseblind` collation is supplied as the UCA at secondary strength, which ignores case (`LowerOptions::collations`). An environment namespace with an empty prefix sets the default element namespace, and a `default-language` dependency sets `DynamicContext::default_language`.

Environment documents, collections and text resources are served to `fn:doc`, `fn:collection`, `fn:unparsed-text` and `fn:json-doc` by the runner's `AvailableDocuments` (`urdr/available.rs`). The static base URI is the test set file's `file:` URI unless the environment sets one, so relative URIs reach files next to the test set; files outside the suite directory are never read.

Each test case gets one outcome:

| Outcome | Meaning |
| --- | --- |
| pass | The result met the expected result. |
| fail | It did not, or the processor could not run the query. |
| error | The harness or processor broke: a panic, an unreadable query file, or a check that could not be evaluated. |
| n/a | A `spec` or other dependency excludes the test. |

A test applies when every `<dependency>` of its test set and test case is met. The processor answers `unicode-version` with the one version its character data comes from, `urdr_collation::UNICODE_VERSION` (maintainer's choice, 21 Nov 2026): tests written for older Unicode data (`fn-normalize-unicode-11*`, `fn-upper-case-19`, `fn-lower-case-19` in the visible set) expect characters those versions left unassigned, so they do not apply. Urdr does not ship old Unicode data to pass them. It answers `xsd-version` with `1.1` only, because casts and lexical forms follow XML Schema 1.1 (`xs:double('+INF')`, year `0000`, lenient `xs:anyURI`), as the validator does (maintainer's choice, 21 Nov 2026); the tests that expect XSD 1.0's stricter rules do not apply. Space-separated values within one dependency are alternatives; `XQ30+` means XQuery 3.0 or later; `satisfied="false"` inverts the dependency. Non-`spec` dependencies are answered by `Processor::supports`.

A test written only for earlier versions of the language under test (`XQ10` or `XQ10 XQ30` in an `XQ31` run, `XP20` in an `XP31` run) runs in the newest of those versions it is written for, with the static and dynamic contexts set to that language version (see [language versions](../query/static-analysis.md#language-versions)), so that every test of the language runs once (maintainer's choice, 21 Nov 2026). Such cases count as applicable; the test set report names the version next to the case name, the JSON report gives it as `spec`, the totals count them as `older`, and the summary line says how many there were. `--exact-spec` (or `RunOptions::older` set to false) counts them as not applicable instead. `--spec XQ10`, `XQ30`, `XP20` and `XP30` run the suite in that version.

### Who checks expected results

The runner checks error codes (matched on local name, `*` matches any), `assert-empty`, `assert-count`, `assert-true`, `assert-false`, `assert-string-value` and `assert-serialization-error` itself, and combines `all-of`, `any-of` and `not`. XPath-based checks (`assert`, `assert-eq`, `assert-deep-eq`, `assert-permutation`, `assert-type`), `assert-xml` and `serialization-matches` go to `Processor::check`, because they need an XPath engine, XML comparison or XSD regexes. About 20% of test cases (6,367) depend on such a check.

How the Urdr processor checks them (maintainer's choice): the expected value of `assert-eq`, `assert-deep-eq` and `assert-permutation` is an XPath expression, which the engine evaluates without a context item; comparing it with the result is done by separate Rust code in the runner (`urdr::compare`), not by the engine's own `eq` or `deep-equal`. A bug in the engine can then make a query wrong, but cannot make a wrong answer look right. `assert-xml` parses the expected text and the serialized result as XML fragments and compares them the same way, with comments and processing instructions included and prefixes ignored. `serialization-matches` uses `urdr-xsd-regex`. Only `assert` and `assert-type` (evaluated as `$result instance of T`) run on the engine, with the result bound to `$result`, because they are free-form XPath. For `assert-eq`, a result that is a single node is compared by its typed value, as `eq` would atomize it. When the result is a single item it is also the context item of an `assert`, as in other test drivers, because a few assertions are written as paths on the result (`<assert>/result/impl = "hello"</assert>`). An `assert` passes when the effective boolean value of its expression is true, as the catalog defines it, so a check such as `$result/*[1][self::a]` passes when it selects a node.

A test's `module` elements are handed to the analyzer as a `ModuleResolver`, which finds a library by its namespace, and the analyzed libraries go to the planner with the main module.

The text of `assert-xml` is XML written as a string (inside CDATA or escaped), so the catalog reader keeps it as text.

### Reports

`--out` receives `<test-set>.json` and `<test-set>.html` for every test set, plus `index.json` and `index.html` with totals and pass rates. CI's `QT3 report` job runs XQ31 and XP31 on every pull request and push to main (except documentation-only changes) and uploads both reports as the `qt3-report` artifact.

### Pass rate

What still fails, the departures from the standard and the features not offered are listed in [conformance exceptions](conformance-exceptions.md).

A pull request that breaks a case passing on `main` fails the job: see [the conformance guard](conformance-guard.md).

Baseline on 19 Nov 2026, with the evaluator of Phase 1 slice 1 (paths, comparisons, literals and global variables only): XQ31 7.4% (2,228 of 30,268 applicable tests), XP31 6.0% (1,308 of 21,958). The Phase 1 gate is 80% of both.

## Holdout split

A secret, deterministic 10% of test cases form the holdout. It measures whether fixes made against the visible set generalise. A test case is in the holdout when the first 8 bytes of `SHA-256(seed || 0x00 || name)` fall in the lowest tenth of their range. The seed is the repository secret `QT3_HOLDOUT_SEED` (at least 16 characters), passed to the runner as `URDR_QT3_HOLDOUT_SEED`; it is never in the repository, so the split cannot be computed from it. A test's membership does not change when other tests are added.

```sh
urdr-qt3 --select visible ...   # everything outside the holdout, full detail
urdr-qt3 --select holdout ...   # the holdout, counts per test set only
urdr-qt3 --select all ...       # default; needs no seed
```

Holdout reports never contain test names or failure reasons. Because the suite is public, the holdout's membership can still be worked out as the complement of the visible report; the maintainer accepted this. The protection is that holdout results are totals only, together with the rule in `CLAUDE.md` that agents must not work on holdout tests.

In CI, the `QT3 report` job uploads `qt3-report` (visible set, full detail) and `qt3-holdout-totals` (counts only) when the secret is available. Pull requests from forks have no secrets, so they get a full-suite report instead.

## Live charts

After each merge to `main`, the QT3 job sends its totals to the maintainer's chart notebook (`scripts/chartbook.sh qt3`), next to the uploaded reports. It sends one line per spec and selection (for example "XQ31 visible" and "XQ31 holdout"), with the commit time on the x axis:

| Identifier | Value |
| --- | --- |
| `qt3-pass-rate` | Pass rate over applicable tests, in percent |
| `qt3-passed` | Number of tests passed |
| `qt3-area-pass-rate` | Pass rate per area of the suite, one line per spec and area: Language (`prod-*`), Functions (`fn-*`, `math-*`, `map-*`, `array-*`, `xs-*`), Operators (`op-*`), Serialization (`method-*`) and Applications (`app-*`, `misc-*`). Visible set only. |

The visible lines are also sent to the charts that put engines side by side, `qt3-engines-pass-rate` and one chart per area (`qt3-area-language`, `qt3-area-functions`, `qt3-area-operators`, `qt3-area-serialization`, `qt3-area-applications`), as "Urdr XQ31" and "Urdr XP31". BaseX and eXist-db add their lines there every week ([comparison](comparison.md#qt3-on-basex-and-exist-db), decision `qt3-references`).

Only totals are sent, and for the holdout only its overall totals, so nothing about which tests are in the holdout leaves CI. Until the runner used the query engine (P1-03) every value was 0, because the stub processor failed every test. Nothing is sent without the `CHARTBOOK_TOKEN` repository secret, and a failed send never fails CI.

## Updating the pinned commit

1. Put the new commit in `crates/urdr-qt3-runner/qt3-commit.txt`.
2. Run `scripts/fetch-testdata.sh`.
3. Update `PINNED_TEST_CASES` and `PINNED_TEST_SETS` in `crates/urdr-qt3-runner/tests/catalog.rs` to the new counts, and say why in the pull request.

Pinned now: `201a6e466940cdfc727f4babfedcde5332b9f578` (14 May 2026), 428 test sets, 31,821 test cases.
