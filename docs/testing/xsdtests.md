# XSD test suite (`urdr-xml-validate`)

The W3C XML Schema test suite ([w3c/xsdtests](https://github.com/w3c/xsdtests)) measures the XSD validator of the schema track (`docs/work-packages/schema.md`, packages SA-01 to SA-03 and SA-09). It has about 41,700 cases: schema tests ("is this schema valid?") and instance tests ("is this document valid against the group's schema?"). It is about 220 MB unpacked and is never committed. The suite is © W3C, under the W3C Document License.

## Getting the suite

```sh
scripts/fetch-xsdtests.sh     # or scripts/fetch-testdata.sh, which fetches every suite
```

This downloads the suite at the commit pinned in `crates/urdr-xml-validate/xsdtests-commit.txt` into `testdata/xsdtests/` (ignored by git) and writes the commit to `testdata/xsdtests/.urdr-commit`. Running it again is a no-op until the pin changes. Set `URDR_XSDTESTS_DIR` to keep the suite elsewhere; the harness reads the same variable.

Without the suite, the harness prints `SKIPPED: XSD test suite not found …` and passes. CI fetches it with the other suites and sets `URDR_REQUIRE_TESTDATA=1`, which turns a missing suite into a failure.

## Running it

```sh
cargo test -p urdr-xml-validate --test xsdtests -- --nocapture
URDR_XSDTESTS_REPORT=target/xsdtests cargo test -p urdr-xml-validate --test xsdtests
```

The harness (`crates/urdr-xml-validate/tests/xsdtests.rs`) prints a summary: totals for schema and instance tests, then one row per contributor and test set. With `URDR_XSDTESTS_REPORT` set to a directory, it also writes `summary.md` and `results.tsv` there, one line per case with its result and reason, so two runs can be compared with `diff`, and `totals.json` with the passed, failed, not supported and skipped counts of schema and instance tests. `scripts/chartbook.sh xsd <dir>` sends those totals to the maintainer's chart notebook: `xsd-pass-rate` (pass rate in %) and `xsd-passed` (count), each with one line for schema tests and one for instance tests. CI does this after each merge to `main`, from the test job. It runs in the regular test job in CI.

## Which cases count

The harness follows the rules in the suite's own metadata schema (`common/xsts.xsd`), with Urdr's processor configuration:

| Token | Why |
| --- | --- |
| `1.1` | The validator follows XSD 1.1 (decision `xsd-version`). Cases only for `1.0` do not apply. |
| `full-xpath-in-CTA` | Type alternatives run full XPath (SA-09). |
| `Unicode_6.0.0` | Of the two Unicode versions the suite names, the one closer to the tables Urdr uses. |

- A `version` on a test set, group or test lists alternatives: the element applies when Urdr supports any of them.
- A `version` on an `expected` outcome lists requirements: the outcome applies when Urdr supports all of them. A case with no applicable outcome does not apply; one with two is a suite error.
- Tests whose current status is `disputed-test` or `disputed-spec` are not run. `queried` tests are run.
- Outcomes the specification leaves open (`indeterminate`, `implementation-defined`, `implementation-dependent`) are not run.
- A case naming a document missing from the suite is a suite error and is not run.

Every case that is not run is listed in `results.tsv` with its reason. No case is edited or special-cased (`CLAUDE.md`).

A group's schema is built once from its schema test, whenever any case of the group runs, and its instance tests are validated against it. A group without a schema test validates its instances against the built-in components and the instances' own location hints. When the validator reports a group's schema invalid, the group's instance tests count as failed.

## Pass rates

A case passes when the validator's verdict (valid or invalid) equals the expected outcome; it fails when it differs; it is "not supported" when the validator cannot decide yet. The pass rate is passed divided by passed, failed and not supported together.

| Cases | Required | Raised by |
| --- | --- | --- |
| Schema tests | 0% today | SA-01, to 90% |
| Instance tests | 0% today | SA-03, to 90% |

The processor reads schemas with `xsd::load_with_xpath`, running assertions with the query engine's XPath (`urdr_xq_exec::SchemaXPath`, SA-09), finding included and imported documents next to the including one in the suite (locations on the web are not fetched; a file that is not well-formed XML is reported to the reader as such), and validates instances with `xsd::validate` (see `docs/xml/validation.md`). A schema or instance document the parser rejects counts as "not supported": the suite's documents are well-formed, so the parser lacks something (XML 1.1, for one). An instance whose validation meets anything unsupported counts as "not supported", even if errors were also found. With the first parts of SA-01, SA-02 and SA-03, substitution groups, `xsi:type`, `xs:redefine`, `xs:override`, open content, assertions, type alternatives and notations, 15,281 schema tests (99.5%) and 25,965 instance tests (98.7%) pass. Two tests disagree on whether a union with `xs:NOTATION` as a member uses `xs:NOTATION` directly: `simple093` (2011, XSD 1.1) says it does and the schema is invalid, `particlesZ007` (2006) says it is valid; Urdr follows the text of the constraint and `simple093`, so `particlesZ007` and its instance fail. `over027` is a valid instance of a schema the suite itself says is invalid (GitHub issue w3c/xsdtests#12), so its instance test fails. One schema test of type alternatives fails: `cta0043` expects a restriction whose element particle has a type table that selects a type not derived from the one its base's table selects to be invalid (Conditional Type Substitutable), which the reader does not check yet. Two schema tests that use assertions fail for other reasons: `complex002` expects `mixed` on `xs:complexType` and on its `xs:complexContent` to be an error when they differ, and `vc901` expects a `vc:minVersion` that is not a decimal to be an error; the reader checks neither yet. One more schema test fails: `complex018` (spec bug 16786) expects a restriction whose only content is open content with a `##other` wildcard to be invalid, which the content check accepts. Six schema tests that use substitution groups fail: `particlesZ033_e`, `_f` and `_g` have content models too large for the Unique Particle Attribution check, like `particlesZ033_c` below, and `elemZ026`, `elemZ027_c` and `particlesV020` are marked "queried" in the suite. Of the other tests that fail, all but three are marked "queried" in the suite, their expected outcome disputed: 22 regular-expression instances that depend on the Unicode version (bug 4113), two `xs:gMonth` values in the form `--MM--` that XSD 1.1 no longer allows, and a union that is its own member (`ste110`). Of the other three, one is an invalid schema accepted because its content model is too large for the Unique Particle Attribution check (`particlesZ033_c`). The other (`s3_4_2_4si03`) expects attribute groups that refer to each other in a circle to be an error, as in XSD 1.0; XSD 1.1 allows them, and the suite's later 1.1 outcomes for the same case (`attgC010`, `attgC020`, `attgD015`) say they are valid, which Urdr follows. The third (`particlesK006`) expects a sequence of one optional element not to restrict an all group that may be empty and has that element, by XSD 1.0's rules for restricting particles; XSD 1.1 compares what the two models allow, and the sequence allows nothing the all group does not.
