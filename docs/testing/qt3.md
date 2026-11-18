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

## Updating the pinned commit

1. Put the new commit in `crates/urdr-qt3-runner/qt3-commit.txt`.
2. Run `scripts/fetch-testdata.sh`.
3. Update `PINNED_TEST_CASES` and `PINNED_TEST_SETS` in `crates/urdr-qt3-runner/tests/catalog.rs` to the new counts, and say why in the pull request.

Pinned now: `201a6e466940cdfc727f4babfedcde5332b9f578` (14 May 2026), 428 test sets, 31,821 test cases.
