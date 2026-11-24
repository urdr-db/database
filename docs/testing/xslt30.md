# XSLT 3.0 test suite (`urdr-xslt30`)

The W3C XSLT 3.0 test suite ([w3c/xslt30-test](https://github.com/w3c/xslt30-test)) is the conformance measure for the XSLT track (`docs/work-packages/xslt.md`). It is never committed.

## Getting the suite

```sh
scripts/fetch-xslt30.sh
```

This downloads the suite at the commit pinned in `crates/urdr-qt3-runner/xslt30-commit.txt` into `testdata/xslt30/` (ignored by git) and writes the commit to `testdata/xslt30/.urdr-commit`. Only `catalog.xml` and `tests/` are checked out, about 300 MB; the implementation reports and admin files of the repository are left out. Running it again is a no-op until the pin changes. Set `URDR_XSLT30_DIR` to keep the suite elsewhere; the tests read the same variable.

`scripts/fetch-testdata.sh` fetches it along with the other suites, so CI has it and its tests run there. CI caches the download by the pinned commit, so it is fetched once per pin. The XSLT 3.0 report job publishes the reports (see [Reports in CI](#reports-in-ci)).

Pinned now: `fddf1cf920087e791f13315d68dfbe874d97dc56` (10 June 2026). Its catalog lists 234 test sets with 14,601 test cases. A few test-set files in the repository are not listed in the catalog; the catalog decides what runs.

## Tests that need the suite

`crates/urdr-qt3-runner/tests/xslt30.rs` checks the reader and the grading on a small fixture catalog (`tests/fixtures/xslt30-mini`), and, when the suite is present, that the whole catalog loads with the pinned counts, that test-case names are unique (the holdout split depends on it) and that a stub run covers every test without a harness error. Without the suite those tests print `SKIPPED: XSLT 3.0 suite not found …` and pass, unless `URDR_REQUIRE_TESTDATA` is set, as it is in CI.

## Catalog reader

`XsltCatalog::load(dir)` (module `urdr_qt3_runner::xslt`) reads `catalog.xml` and every test set it lists into plain Rust structs: environments (source documents, stylesheets, packages, schemas, collations, collections, resources, parameters and output settings), dependencies, the `<test>` element (stylesheets, packages, initial template, mode or function with their parameters, stylesheet parameters, output settings) and the full assertion tree. Paths are resolved against the test-set file. XPath assertions and parameters keep the namespaces in scope where the catalog wrote them, because they may use prefixes declared there. Like the QT3 reader it is strict: an unknown element is an error, so a change in the suite is noticed.

## Running the suite

```sh
cargo run --release -p urdr-qt3-runner --bin urdr-xslt30 -- --out target/xslt30-report
```

Options: `--out` (report directory), `--suite` (suite directory), `--set PREFIX` (only test sets whose name starts with the prefix; repeatable), `--select all|visible|holdout` and `--budget SECS` (15 minutes by default), as for QT3.

The binary runs `UrdrXsltProcessor`, which compiles each test's stylesheet with `urdr-xslt` and runs it with `urdr_xslt::transform` (`--stub` runs the stub processor instead, which fails every applicable test with "not supported"). Static parameters from the test are evaluated with the static-expression evaluator, other parameters and the initial mode's `select` with XPath. Source documents are read with the stylesheet's `xsl:strip-space` rules; a source marked for streaming is read whole, `validation="skip"` is accepted (other validation is not supported), and a source's `select` picks the node the test starts from; the environment's documents, and any other file of the suite, are what `fn:doc` and `document()` can read. The principal result and each `xsl:result-document` output come back with the serialization parameters of their output definition (`xsl:output`, character maps and the attributes of `xsl:result-document`), and `serialization-matches`, `assert-serialization` and `assert-xml` serialize with those; a byte order mark, when asked for, is kept at the start of the text. Results are document nodes unless `build-tree` or the test's `output/@tree="no"` says otherwise (the `json` and `adaptive` methods serialize the raw sequence). The test's `output/@file`, resolved against the test set, is the base output URI (`TransformOptions::base_output_uri`), which `current-output-uri()` returns; `#absent` or no file leaves it absent. `xsl:result-document` outputs are graded by `assert-result-document`. Each transformation stops after 30 seconds (`urdr:TIME0001`), although the engine only checks its deadline at axis steps, so a test spending its time in function calls can run longer. Initial functions and the parameters of the initial mode, template or function are passed as the test gives them. A parameter with an `as` type is converted to that atomic type first, because the catalog writes most values as strings. `xsl:message` outputs are collected through a `TraceSink` for `assert-message`, also when the transformation fails, and `xsl:assert` checks are on. Packages come from the test's `package` elements through a `urdr_xslt::PackageLoader`; the name and version written in a package file win over the catalog's, which differ for a few tests (`override-f-024`). Features the template engine does not have yet report "not supported".

On the pinned suite this passes about 93.0% of the applicable tests (7,553 of 8,124, `unicode-90` included; 90.3% before the `xsl:number` fixes below, the `xsl:context-item` type check, `XTDE3340` for an unknown accumulator, `[xsl:]default-collation` on any element, which the `collations` set tests, `current-output-uri()`, raw results for `tree="no"`, which most `initial-function` tests use, computed `order`, `data-type` and `collation` on `xsl:sort`, `XTDE1480` for `xsl:result-document` in temporary output state and an absent focus in `xsl:on-completion`). The largest groups of the remaining failures are a wrong or missing error code (177), `assert-xml` mismatches (155, mostly whitespace text nodes and namespace declarations the expected results leave out), the base URI of constructed nodes (20) and `xsl:evaluate`. Before X-04 it passed 76% (6,185 of 8,173); the largest groups of failures were then packages (378), `assert-xml` mismatches, unimplemented instructions (`xsl:merge`, `xsl:on-empty`, `xsl:where-populated`, `xsl:source-document`, `xsl:assert`, about 280 together), accumulators (73) and the namespace axis (55). With the instructions of X-02 part 3, the `on-empty` set passes 71 of 72 applicable tests, `where-populated` 25 of 27, `on-non-empty` 12 of 14, `assert` 9 of 9, `message` 43 of 45, `merge` 66 of 77, `accumulator` 41 of 67, and the 48 namespace-axis tests that now apply all pass. With stylesheet packages (X-04), the package sets (`accept`, `expose`, `override`, `package`, `package-version`, `use-package`) pass 308 of 351 applicable tests. Of the rest, 21 differ only in whitespace text nodes the expected results leave out (`package-003` to `package-022`, `use-package-170` to `use-package-173`); namespace aliases and decimal formats are not yet local to a used package (`use-package-101`, `-103`, `-108`, `-108b`, `override-misc-006`); `use-package-203b`, `-204b`, `-206b` and `-210b` expect the lowest matching version where the others expect the highest; `package-021err` and `package-022err` are not well-formed; and `package-200` expects `XTSE3000` for an invalid version range where `use-package-291` to `-294` expect `XTSE0020`, which Urdr raises. The `number` set passes 265 of 271: Unicode symbol sequences (`①`, `❶`, `⒈`...), German numbers of a million and more and CLDR ordinal names count now, and a union `count` pattern such as `chapter|section` is tested node by node instead of selecting every match in the document, which took some tests past the 30-second limit. The `output`, `result-document` and `character-map` sets pass 315 of 391 applicable tests; most of the rest need `xsl:merge` or URI escaping in the serializer.

A processor implements `XsltProcessor`: `transform` runs a test case and returns an `XsltRun` with the principal result (a value, an error or "not supported"), the secondary result documents by their `href`, the `xsl:message` outputs and any warnings. `assert-string-value` without `normalize-space` ignores whitespace at both ends of the two values, because many expected values leave out whitespace the specification has a processor write there (Martin's choice, 23 November 2026). The runner grades `error`, `assert-empty`, `assert-string-value`, `assert-serialization-error`, `all-of`, `any-of`, `not`, `assert-result-document`, `assert-message` and `assert-warning` itself, and hands the rest (`assert`, `assert-eq`, `assert-deep-eq`, `assert-count`, `assert-type`, `assert-xml`, `serialization-matches`, `assert-serialization`, `assert-posture-and-sweep`) to `XsltProcessor::check`. A transformation the processor cannot run fails, whatever its assertions say, so a `not` assertion cannot turn "not supported" into a pass.

### Which tests apply

A test applies when every dependency of its test set and test case is met:

- `spec`: the runner tests XSLT 3.0. `XSLT30`, `XSLT10+`, `XSLT20+` and `XSLT30+` apply; `XSLT20`, `XSLT10` and `XSLT10 XSLT20` (behaviour of older processors that 3.0 changed) do not, and neither do `XSLT40+` tests. Version 1.0 and 2.0 stylesheets still run, in backwards-compatible mode (decision 69).
- `feature`: the processor offers what the XSLT track builds: a basic XSLT 3.0 processor with `backwards_compatibility`, `higher_order_functions` and `serialization`, plus `XPath_3.1`, `dtd`, `built_in_derived_types` and `streaming-fallback` (constructs written for streaming run without streaming). `namespace_axis` is offered too. `streaming`, `schema_aware`, `dynamic_evaluation` (`xsl:evaluate`), `XML_1.1`, `XSD_1.1`, `disabling_output_escaping`, `HTML4`, `HTML5` and `xsl-stylesheet-processing-instruction` are not offered, so their tests do not apply. Streaming arrives with X-05.
- `unicode-version`: only the Unicode version Urdr's character data comes from (`urdr_collation::UNICODE_VERSION`) applies, as for QT3.
- Other kinds (`year_component_values`, `combinations_for_numbering`, ...) are answered as supported for now.

With the stub, 9,633 of the 14,601 tests apply. Most of the rest need streaming (2,896), are XSLT 2.0-only (1,097) or need schema awareness (672).

### Reports

The reports are the same as QT3's (`write_suite_reports`): `<test-set>.json` and `.html` per test set, plus `index.json` and `index.html` with totals and pass rates, titled "XSLT 3.0". The commit shown is the XSLT suite's.

## Holdout split

The XSLT suite uses the QT3 holdout rule and seed (`docs/testing/qt3.md#holdout-split`): a test case is in the holdout when the first 8 bytes of `SHA-256(seed || 0x00 || name)` fall in the lowest tenth of their range. Test-case names are unique across the suite, so membership is well defined. `--select visible` and `--select holdout` need `URDR_QT3_HOLDOUT_SEED`; holdout reports carry counts only.

## Reports in CI

The **XSLT 3.0 report** job in `ci.yml` (steps in `.github/actions/xslt30`, shared with `extras.yml`) runs on pushes to `main`, and on pull requests that change `urdr-qt3-runner` or a crate it depends on, or carry the `ci: xslt30` label (decision `ci-labels`). It builds `urdr-xslt30` in release mode and, with the `QT3_HOLDOUT_SEED` secret, runs the visible set in full and the holdout as counts only, exactly as the QT3 job does; the seed reaches the runner only through the environment, and the holdout's case names appear neither in the log nor in the artifacts. Without the secret (pull requests from forks) it reports on the whole suite.

The run summary shows the pass rate of each selection and, with the holdout, how many points apart the two are; a gap of more than 3 points (the X-04 target) adds a warning but never fails the job. The reports are the `xslt30-report` and `xslt30-holdout-totals` artifacts, kept for 7 days from `main` and 1 day from pull requests. Both runs together took 5 minutes on a 4-core machine (November 2026). Each run has a time budget (20 minutes for the visible set, 5 for the holdout, 25 for the whole suite) after which the cases not yet run count as errors, so a slowdown lowers the pass rate instead of cancelling the job. Like QT3, each run is capped at about 5 GB of memory.
