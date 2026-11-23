# RELAX NG test suite (`urdr-xml-validate`)

James Clark's RELAX NG test suite measures the RELAX NG validator of the schema track (`docs/work-packages/schema.md`, package SA-11). It comes from Jing and Trang ([relaxng/jing-trang](https://github.com/relaxng/jing-trang), BSD licence) and has two files:

- `spectest.xml`: 385 test cases written for the RELAX NG specification. Each holds one schema, either *incorrect* (a processor must reject it) or *correct* followed by documents that are *valid* or *invalid* against it, 580 documents in all. Some cases also hold the files that the schema's `include` and `externalRef` elements name.
- `compacttest.xml`: 87 test cases for the compact syntax, each a compact schema, correct or incorrect, and for most correct ones the XML schema it stands for. (One more entry is marked `bug` and is not a test case.)

The files are never committed.

## Getting the suite

```sh
scripts/fetch-rngtests.sh     # or scripts/fetch-testdata.sh, which fetches every suite
```

This downloads only those two files at the commit pinned in `crates/urdr-xml-validate/jing-trang-commit.txt` into `testdata/rngtests/` (ignored by git) and writes the commit to `testdata/rngtests/.urdr-commit`. Running it again is a no-op until the pin changes. Set `URDR_RNGTESTS_DIR` to keep the files elsewhere; the harness reads the same variable.

Without the suite, the harness prints `SKIPPED: RELAX NG test suite not found …` and passes. CI fetches it with the other suites and sets `URDR_REQUIRE_TESTDATA=1`, which turns a missing suite into a failure.

## Running it

```sh
cargo test -p urdr-xml-validate --test rngtests -- --nocapture
URDR_RNGTESTS_REPORT=target/rngtests cargo test -p urdr-xml-validate --test rngtests
```

The harness (`crates/urdr-xml-validate/tests/rngtests.rs`) prints totals for schema cases ("is this schema correct?") and instance cases ("is this document valid?"), then one row per section of the specification. The last test suites in the file name no section; they are listed by their description ("Regressions", "Datatype problems" and so on). With `URDR_RNGTESTS_REPORT` set to a directory, it also writes `summary.md` and `results.tsv` there, one line per case with its result and reason.

## The compact syntax suite

A second test in the same file runs `compacttest.xml`. An incorrect compact schema passes when `rng::load_compact` rejects it. A correct one is correct compact syntax but need not be a correct RELAX NG schema (some start with a value, to test how values translate). It passes when it is read exactly as its XML form: both give the same simplified schema (compared through `Schema::simplified_form`), or both are rejected. A correct case without an XML form passes when it loads. With `URDR_RNGTESTS_REPORT` set, the results go to `compact-summary.md` and `compact-results.tsv`.

## How cases are run

The suite is read with the base URI `http://rngtests.invalid/spectest.xml`. A case's files live under `http://rngtests.invalid/`: a `resource name="x"` inside `dir name="sub"` is `http://rngtests.invalid/sub/x`. The schema's relative references resolve against the base URI (and any `xml:base` in the schema), so `href="sub/x"` finds that file. Nothing is fetched from the network.

A schema case passes when the processor accepts a correct schema or rejects an incorrect one. An instance case passes when the processor's verdict on the document matches the suite. When the processor rejects a correct schema, the case's documents count as failed; when it cannot read the schema yet, they count as "not supported". No case is edited, skipped or special-cased (`CLAUDE.md`).

## Pass rates

The pass rate is passed divided by passed, failed and not supported together.

| Cases | Required | Today |
| --- | --- | --- |
| Schema cases | 95% (SA-11) | 100% |
| Instance cases | 95% (SA-11) | 100% |
| Compact syntax cases | 95% (SA-11) | 100% |

The processor is `rng::load_with` and `rng::validate` (`docs/xml/validation.md`). Every case gives the expected verdict.
