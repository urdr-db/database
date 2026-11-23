# DTD validity tests (`urdr-xml-validate`)

DTD validation (package SA-10) is measured on the W3C XML conformance
suite (xmlts20130923), which the parser's well-formedness tests also use
(`crates/urdr-xml-parse/tests/xmlconf.rs`).

```sh
scripts/fetch-xmlconf.sh      # or scripts/fetch-testdata.sh
cargo test -p urdr-xml-validate --test dtd_conformance -- --nocapture
```

`crates/urdr-xml-validate/tests/dtd_conformance.rs` takes every XML 1.0
(fifth edition) test of type `valid` or `invalid`. It parses the
document with `parse_document`, loading external entities from the
suite's own files, and checks it with `dtd::validate`. A `valid` test
passes with no validity error, and an `invalid` test with at least one.
`not-wf` and `error` tests belong to the parser and are not counted. The
test prints every failure and the totals, and needs 95% to pass.

Without the suite the test prints `SKIPPED` and passes, unless
`URDR_REQUIRE_TESTDATA` is set, as in CI.

## Results

956 of 957 pass (99.9%): all 728 `valid` tests and 228 of 229 `invalid`
tests. The one failure is `hst-bh-005` (`eduni/misc/005.xml`), which
declares `xmlns:xml` on an element without declaring it in the DTD. A
tree cannot show a declaration of the `xml` prefix, which every element
has in scope.
