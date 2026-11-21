# XSLT 3.0 test suite (`urdr-xslt30`)

The W3C XSLT 3.0 test suite ([w3c/xslt30-test](https://github.com/w3c/xslt30-test)) is the conformance measure for the XSLT track (`docs/work-packages/xslt.md`). It is never committed.

## Getting the suite

```sh
scripts/fetch-xslt30.sh
```

This downloads the suite at the commit pinned in `crates/urdr-qt3-runner/xslt30-commit.txt` into `testdata/xslt30/` (ignored by git) and writes the commit to `testdata/xslt30/.urdr-commit`. Only `catalog.xml` and `tests/` are checked out, about 300 MB; the implementation reports and admin files of the repository are left out. Running it again is a no-op until the pin changes. Set `URDR_XSLT30_DIR` to keep the suite elsewhere; the tests read the same variable.

`scripts/fetch-testdata.sh` fetches it along with the other suites, so CI has it and its tests run there. CI caches the download by the pinned commit, so it is fetched once per pin. CI does not publish an XSLT report yet.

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

The binary runs `UrdrXsltProcessor`, which compiles each test's stylesheet with `urdr-xslt` (`--stub` runs the stub processor instead, which fails every applicable test with "not supported"). Until the template engine exists (work package X-02) it only compiles: a test passes when it expects a static error and the stylesheet fails with that error; a stylesheet that compiles fails with "not supported: the stylesheet compiles; running it needs X-02". Static parameters from the test are evaluated with the static-expression evaluator. Packages (`xsl:package`, `xsl:use-package`) are reported as not supported until X-04.

On the pinned suite this passes 327 of 9,633 applicable tests. 8,916 stylesheets compile, 224 tests that expect a static error compile without it (mostly checks across declarations, such as duplicate names, unknown modes, templates and attribute sets, which X-01's second part adds), 378 need packages, and 12 fail with a different error than expected: tests that need runtime functions (`fn:transform`, the namespace axis, `load-xquery-module`), an embedded stylesheet named by a fragment (`include-0102`), a package or a schema, and `iterate-024`, whose stylesheet has two static errors while the test accepts only one of them.

A processor implements `XsltProcessor`: `transform` runs a test case and returns an `XsltRun` with the principal result (a value, an error or "not supported"), the secondary result documents by their `href`, the `xsl:message` outputs and any warnings. The runner grades `error`, `assert-empty`, `assert-string-value`, `assert-serialization-error`, `all-of`, `any-of`, `not`, `assert-result-document`, `assert-message` and `assert-warning` itself, and hands the rest (`assert`, `assert-eq`, `assert-deep-eq`, `assert-count`, `assert-type`, `assert-xml`, `serialization-matches`, `assert-serialization`, `assert-posture-and-sweep`) to `XsltProcessor::check`. A transformation the processor cannot run fails, whatever its assertions say, so a `not` assertion cannot turn "not supported" into a pass.

### Which tests apply

A test applies when every dependency of its test set and test case is met:

- `spec`: the runner tests XSLT 3.0. `XSLT30`, `XSLT10+`, `XSLT20+` and `XSLT30+` apply; `XSLT20`, `XSLT10` and `XSLT10 XSLT20` (behaviour of older processors that 3.0 changed) do not, and neither do `XSLT40+` tests. Version 1.0 and 2.0 stylesheets still run, in backwards-compatible mode (decision 69).
- `feature`: the processor offers what the XSLT track builds: a basic XSLT 3.0 processor with `backwards_compatibility`, `higher_order_functions` and `serialization`, plus `XPath_3.1`, `dtd`, `built_in_derived_types` and `streaming-fallback` (constructs written for streaming run without streaming). `streaming`, `schema_aware`, `dynamic_evaluation` (`xsl:evaluate`), `namespace_axis`, `XML_1.1`, `XSD_1.1`, `disabling_output_escaping`, `HTML4`, `HTML5` and `xsl-stylesheet-processing-instruction` are not offered, so their tests do not apply. Streaming arrives with X-05.
- Other kinds (`year_component_values`, `combinations_for_numbering`, ...) are answered as supported for now; the processor will answer them precisely once it runs stylesheets.

With the stub, 9,633 of the 14,601 tests apply. Most of the rest need streaming (2,896), are XSLT 2.0-only (1,097) or need schema awareness (672).

### Reports

The reports are the same as QT3's (`write_suite_reports`): `<test-set>.json` and `.html` per test set, plus `index.json` and `index.html` with totals and pass rates, titled "XSLT 3.0". The commit shown is the XSLT suite's.

## Holdout split

The XSLT suite uses the QT3 holdout rule and seed (`docs/testing/qt3.md#holdout-split`): a test case is in the holdout when the first 8 bytes of `SHA-256(seed || 0x00 || name)` fall in the lowest tenth of their range. Test-case names are unique across the suite, so membership is well defined. `--select visible` and `--select holdout` need `URDR_QT3_HOLDOUT_SEED`; holdout reports carry counts only.
