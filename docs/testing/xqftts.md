# XQuery Full Text Test Suite (`urdr-xqftts`)

The W3C XQuery and XPath Full Text 1.0 Test Suite (XQFTTS) is the conformance measure for W3C XQuery Full Text (`docs/work-packages/full-text.md`, FT-06, target 85% of applicable tests). The W3C no longer hosts it in a repository, so Urdr uses the [LeoWoerteler/XQFTTS](https://github.com/LeoWoerteler/XQFTTS) mirror. It is never committed.

## Getting the suite

```sh
scripts/fetch-xqftts.sh
```

This downloads the suite at the commit pinned in `crates/urdr-qt3-runner/xqftts-commit.txt` into `testdata/xqftts/` (ignored by git) and writes the commit to `testdata/xqftts/.urdr-commit`. The mirror keeps several releases; only the latest staging area (`TestSuiteStagingArea`, version 1.0.4 plus later fixes) is checked out, its catalog, XQuery queries, expected results and source documents, about 10 MB, moved to the top of `testdata/xqftts/`. Running it again is a no-op until the pin changes. Set `URDR_XQFTTS_DIR` to keep the suite elsewhere; the tests read the same variable.

`scripts/fetch-testdata.sh` fetches it along with the other suites. In CI (`URDR_REQUIRE_TESTDATA=1`) a missing suite fails the tests instead of skipping them.

## In CI

`crates/urdr-qt3-runner/tests/xqftts.rs` checks on every pull request that the whole catalog loads with the pinned counts, that the engine runs every test case without a harness error, and that it passes at least 85% of applicable tests (`engine_passes_enough_of_the_suite`).

Pinned now: `ef604a68ed841234ff640d98ee97c196d364e1f3`. Its catalog has 692 test cases in 85 groups that hold test cases.

## How a test works

A test case has one query. `<input-file>` binds an external variable (always `$input-context`) to a source document, and `<contextItem>` sets the context item to one. The expected results and expected errors are alternatives: any one of them passes.

**Unsupported-feature errors never pass** (maintainer's choice, 24 Nov 2026). Full Text lets an implementation leave out optional parts and say so with an error (`FTST0001` to `FTST0007` and `FTST0010` to `FTST0015`), and the suite lists those errors as alternatives to the right answer. Urdr offers every part of Full Text, so such an error is always a failure, even where the catalog accepts it. Other errors, such as `FTST0008` for a stop-word list that does not exist, pass where the catalog lists them.

**Auxiliary resources.** A test names the stop-word lists, thesauri and stemming dictionary it needs (`<aux-URI>`); the catalog's `<sources>` give each one's URI and file. The runner makes them available the way documents in the database are (maintainer's choice, 24 Nov 2026): a thesaurus as an XML document at its URI, a stop-word list as a text resource at its URI. Lists marked `##default` are the engine's defaults and are not loaded, and files missing on purpose (`intentionally-missing`) are not made available, so queries naming them fail. Stemming dictionaries are not loaded: English stemming is the engine's own (Snowball), so the score measures real stemming.

Results are compared as for XQUTS: the serialized result and the expected file are parsed as XML content and compared node by node; for `XML`, two well-formed documents are compared as documents. `Ignore` and `Inspect` only need the query to succeed.

## Running the suite

```sh
cargo run --release -p urdr-qt3-runner --bin urdr-xqftts -- --out target/xqftts-report
```

Options as for the XQUTS runner: `--out`, `--suite`, `--set PREFIX` (test groups by the start of their name, such as `MinimalConformance / Examples`), `--select all|visible|holdout` (the QT3 holdout rule and seed), `--budget SECS` and `--stub`. Reports are written per test group, in the QT3 format. `--cores N` sets how many threads the query of a test may use (the machine's cores, at most four, when it is not given; `0` turns the option off), as for QT3.

### Where Urdr stands

Before Full Text is parsed (24 Nov 2026): 27 of 692 pass (3.9%), the tests that expect a syntax error.

With `contains text` evaluated (24 Nov 2026): 685 of 692 pass (99.0%). 31 of the passes are `Inspect` tests, mostly scores, which pass whenever the query succeeds; without them, 654 of 661 pass (98.9%). The 7 failures: two tests use the suite's default stop-word list, which Urdr does not have; one expects `AIDS` not to stem to `AID`; two search Chinese text, which Urdr does not cut into words, and expect either `FTST0009` or the reference implementation's words; two (`xquery-xpath-composability-queries-results-q9` and `q9b`) find a different set of books for a `window` with stemming.
