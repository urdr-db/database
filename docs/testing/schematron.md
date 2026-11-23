# Schematron conformance suite (`urdr-xml-validate`)

The Schematron conformance suite measures the Schematron validator of the schema track (`docs/work-packages/schema.md`, package SA-12). It comes from [Schematron/schematron-conformance](https://github.com/Schematron/schematron-conformance) (MIT licence), the suite SchXslt runs: 50 test cases, one file each, 43 under `core/` and 7 under `svrl/`. A case holds the documents, one or more schemas (one per query binding) and the expected verdict: `valid`, `invalid` or `error` (the schema must be rejected). Some cases add XPath expectations that must hold on the SVRL report.

The files are never committed.

## Getting the suite

```sh
scripts/fetch-schematron-tests.sh   # or scripts/fetch-testdata.sh, which fetches every suite
```

This downloads the test cases at the commit pinned in `crates/urdr-xml-validate/schematron-conformance-commit.txt` into `testdata/schematron/` (ignored by git). Set `URDR_SCHEMATRON_TESTS_DIR` to keep them elsewhere.

## Running it

```sh
cargo test -p urdr-xml-validate --test schematron_conformance -- --nocapture
URDR_SCHEMATRON_REPORT=target/schematron cargo test -p urdr-xml-validate --test schematron_conformance
```

The harness (`crates/urdr-xml-validate/tests/schematron_conformance.rs`) runs every case with the query engine's XPath (`urdr_xq_exec::SchemaXPath`, a dev-dependency) and prints one line per case and the total; with `URDR_SCHEMATRON_REPORT` set it also writes `results.tsv`. Each document of a case is written out and read again as a document of its own, with base URI `http://schematron.invalid/<filename>`, so includes and `documents` find each other. A case passes when every schema in it gives the expected verdict and every SVRL expectation holds; `error` cases pass when loading or running fails. No case is edited, skipped or special-cased. Without the suite the test prints `SKIPPED`; CI fetches it and sets `URDR_REQUIRE_TESTDATA=1`, which turns a missing suite into a failure. The bar is 90%.

## Pass rate

45 of 50 cases (90.0%).

## Known disagreements

The suite contradicts itself on variable scope: `let-scope-pattern-01` expects a pattern's variable to be local to the pattern (the 2020 edition), while `let-pattern-global-01`, `let-name-collision-error-05` and `-06` expect it to be global (the 2016 edition, and SchXslt). Urdr follows the second (decision `schematron-variables`), so `let-scope-pattern-01` fails. `xslt-key-01`, `xslt-key-element-content-01` and `svrl-property-copy-of` need XSLT and fail until the XSLT track provides it (decision `schematron-xslt-parts`). `let-value-element-content-01` also fails: its first schema asserts `count(html:p) = 1` on the document `<element/>`, which no reading of the rules makes true; it looks like a mistake in the case and is reported here rather than worked around.
