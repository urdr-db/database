# XQuery Update Test Suite (`urdr-xquts`)

The XQuery Update Test Suite (XQUTS) is the conformance measure for the update track (`docs/work-packages/update.md`, U-00). The W3C no longer hosts it in a repository, so Urdr uses the [LeoWoerteler/XQUTS](https://github.com/LeoWoerteler/XQUTS) mirror. It is never committed.

## Getting the suite

```sh
scripts/fetch-xquts.sh
```

This downloads the suite at the commit pinned in `crates/urdr-qt3-runner/xquts-commit.txt` into `testdata/xquts/` (ignored by git) and writes the commit to `testdata/xquts/.urdr-commit`. Only the catalog, the XQuery queries, the expected results and the source documents are checked out, about 8 MB. Running it again is a no-op until the pin changes. Set `URDR_XQUTS_DIR` to keep the suite elsewhere; the tests read the same variable.

`scripts/fetch-testdata.sh` fetches it along with the other suites, and the CI test job caches it by the pinned commit. In CI (`URDR_REQUIRE_TESTDATA=1`) a missing suite fails the tests instead of skipping them.

## In CI

`crates/urdr-qt3-runner/tests/xquts.rs` checks on every pull request that the whole catalog loads with the pinned counts, that the stub covers every test case without a harness error, and that the engine passes at least 85% of the applicable tests (U-02's target) with no harness error. The engine run takes about a second.

Pinned now: `00ab16bf152d0c9a6e6e531ce297a51b0a84a58b`. Its catalog (XQUTS 1.0.1) has 815 test cases in 49 groups that hold test cases.

## How a test works

A test case has one or more *states*, run in order on the same documents. State 0 is usually an updating query; its pending update list is applied to the documents, and state 1 runs a query that reads the changed documents and is compared with an expected result. A state may instead expect an error, and then changes nothing. A state that lists both expected results and expected errors accepts any of them (maintainer's choice, 23 Nov 2026): the use cases list both where the answer depends on the data, and the next state then lists a result for each case, as QT3's `any-of` does. Documents stored with `fn:put` can be read with `fn:doc` in later states.

External variables (`<input-file>`) are bound to the test case's copy of a source document, in its latest version; `<input-URI>` variables hold a source's `file:` URI. Every test case starts again from the files on disk.

Results are compared as XML: the serialized result and the expected file are both parsed as the content of a wrapper element and compared node by node, for the `XML`, `Fragment` and `Text` comparisons alike. For `XML`, when both are well-formed documents they are compared as documents instead, so whitespace outside the document element (layout in the expected files) does not count. `Ignore` and `Inspect` only need the query to succeed.

## Running the suite

```sh
cargo run --release -p urdr-qt3-runner --bin urdr-xquts -- --out target/xquts-report
```

Options as for the XSLT 3.0 runner: `--out`, `--suite`, `--set PREFIX` (test groups by the start of their name, such as `Minimal Conformance / InsertExpressions`), `--select all|visible|holdout` (the QT3 holdout rule and seed), `--budget SECS` and `--stub`. Reports are written per test group, in the QT3 format. `--cores N` sets how many threads the query of a test may use (the machine's cores, at most four, when it is not given; `0` turns the option off), as for QT3.

### Which tests apply

A group may depend on an optional feature. Urdr offers every revalidation mode (`revalidation:skip`, `strict` and `lax`; decision `update-revalidation`) and `full-axis`, so the groups written for processors without a mode (`… Unsupported`) do not apply. It offers the update static typing feature: as in QT3, the runner checks static types (`check_static_types`) only for the tests that need the feature. It offers `fn:put` only of documents and elements, so the `put:comment`, `put:text`, `put:attribute` and `put:processing-instruction` groups do not apply and their `-fail` counterparts do.

The runner is schema-aware. A source document that names a schema of the catalog (`books.xml` names `books.xsd`) is read validated against it, and `import schema` finds the catalog's schemas by target namespace, so the tests that check which types an update keeps (`Revalidation Declaration Skip`) and how updated trees are revalidated apply. The catalog lists no library modules; a query that imports one finds the library modules in its own directory by the namespace each declares.

### Where Urdr stands

On the pinned suite, with the in-memory update engine of U-02: 807 of the 808 applicable tests pass, 7 do not apply. The one failure is believed wrong: in the group for processors that offer `revalidation:lax`, it expects `XUST0026` (lax revalidation not supported) from its first state, and a result from its second. Before the runner was schema-aware, 712 of 712 passed and 103 did not apply; with typed updates but `skip` only, 741 of 742; before update static typing, 780 of 781.

A document stored with `fn:put` is written out and read back, as a file would be, so a stored element becomes the document element of a new document.
