# Conformance exceptions

The goal for XPath, XQuery and XSLT is that every applicable test of the W3C suites passes (the maintainer, 25 Nov 2026). This page lists where Urdr is not there:

- what does not pass and why;
- where Urdr departs from the standard or from a test on purpose;
- which optional features it does not offer, so their tests do not apply.

Keep it current: a pull request that makes a listed test pass, or adds a departure, updates this page in the same change. Holdout tests are counted here, never named (see [QT3](qt3.md#holdout-split)).

## Where the suites stand

Measured on 25 Nov 2026, with every test case run (`--select all`):

| Suite | Applicable | Pass | Fail | Not applicable |
|---|---:|---:|---:|---:|
| QT3, XQuery 3.1 | 31,631 | 31,630 | 1 | 190 |
| QT3, XPath 3.1 | 22,462 | 22,462 | 0 | 9,359 |
| XSLT 3.0 | 11,840 | 11,653 | 187 | 2,761 |
| XQuery Update (XQUTS) | 808 | 807 | 1 | 7 |
| XQuery Full Text (XQFTTS) | 692 | 685 | 7 | 0 |

Most tests that do not apply are written for another version of the language. These include:

- XQuery tests in an XPath run;
- tests for XSLT 2.0 only (1,098);
- tests for older Unicode data (1,460 need Unicode 9.0).

The rest need an optional feature that Urdr does not offer (below).

## Departures decided on purpose

These are choices, so their tests stay failing or do not apply.

- **XML Schema 1.1 only** (maintainer, 21 Nov 2026). Casts, lexical forms and the validator follow XSD 1.1. The tests that expect XSD 1.0's stricter rules do not apply: 37 in the XQuery run and 19 in the XPath run. The XSLT runner offers `XSD_1.1` for the same reason, so the XSD 1.0 variants of the `regex-syntax` tests, `type-available-0151` and `error-0905a` do not apply, and `xsl:namespace` takes any namespace URI that XSD 1.1 accepts. See [QT3](qt3.md).
- **One Unicode version** (maintainer, 21 Nov 2026). Character data comes from one Unicode version. Tests for older versions expect characters those versions left unassigned, so they do not apply. Urdr does not ship old Unicode data.
- **Unsupported-feature errors never pass in Full Text** (maintainer, 24 Nov 2026). Urdr offers every part of Full Text, so an `FTST0001`-style error is always a failure, even where the catalog accepts it. See [XQFTTS](xqftts.md).
- **Offline test runs and no schema location hints.** The server can let queries fetch from hosts it opens with `--allow-host`, but the conformance runners stay offline and do not offer `remote_http`. `import schema` does not follow location hints. So the tests that need `remote_http` (2) or `schema-location-hint` (3) do not apply.
- **A union of streamed nodes is accepted beyond the streamability rules** (section 19.10 allows a processor to go further). `sx-union-202` expects the specification's `XTSE3430` and fails. Seventeen other streaming tests need the rule. See [xslt.md](../xslt.md).
- **`xsl:evaluate` reports `XTDE3160`** for a target expression with a static error, as the specification says. `evaluate-042` expects the expression's own `XPST0008`.
- **`xsl:use-package` picks the highest matching version.** The runner answers `package_version_resolution` accordingly, so the tests written for the lowest version do not apply.
- **`validate` also uses the schemas the host has loaded** (maintainer, 25 Nov 2026). The specification validates against the in-scope schema definitions only. Urdr looks in the host's schemas too when none of those declares the node, so `validate-as-107` passes without `import schema`. Names in the query still need the import. See decision [`validate-host-schemas`](../decisions/validate-host-schemas.md).
- **`fn:put` stores documents and elements only.** The XQUTS groups for comments, text, attributes and processing instructions do not apply. See [XQUTS](xquts.md).

## Tests we believe are wrong

Urdr does what the specification says here. Each test is reported, not special-cased (`CLAUDE.md`).

- **`ST-Data001`** (QT3, static typing). It binds `/*`, whose static type is `element()`, to a variable of type `element(*, mc:mixedType)`. Under the static typing feature this is a type error (`XPTY0004`) before `fn:data` runs. The test expects `FOTY0012` from `fn:data`.
- **`package-021err` and `package-022err`** (XSLT). The used package declares a function named `me:function1#0`. The arity was added to the declaration as well as to `xsl:accept` when erratum E36 was applied. That name is not a valid QName, so Urdr raises `XTSE0020`. The tests expect `XTSE3050`.
- **`package-200`** (XSLT). It expects `XTSE3000` for an invalid package version range. `use-package-291` to `-294` expect `XTSE0020` for the same mistake, which Urdr raises.
- **`sx-MapExpr-007` and `si-fork-814`** (XSLT). A map constructor `map{...}` with two equal keys raises `XQDY0137`, as XPath 3.1 says (section 3.11.1.1). The tests expect `XTDE3365`, which XSLT 3.0 gives for duplicate keys in `xsl:map` only.
- **`key-070`** (XSLT). It expects `key('i', xs:double('NaN'))` to find nothing, the XSLT 2.0 rule (`eq`). XSLT 3.0 compares key values with `deep-equal` (section 20.2.2), under which `NaN` equals `NaN`, so Urdr finds the item.
- **`iterate-024`** (XSLT). The stylesheet has two errors: an unknown attribute (`XTSE0090`) and `xsl:on-completion` in the wrong place (`XTSE0010`). The test accepts only the second, and Urdr reports the first.

## Optional features not offered

Their tests do not apply. Each feature could be added later to bring its tests in.

- **QT3:**
  - `fn-format-integer-CLDR` (2);
  - the `CB` calendar and the `xib` language in date formatting;
  - the `FULLY-NORMALIZED` form;
  - XML 1.0 before its fifth edition.

## Still failing, to fix

- **QT3:** nothing besides `ST-Data001` above. `itunes` passes since repeated filters are answered from a lookup table ([evaluation](../query/evaluation.md#evaluation-p1-03-decision-27)); it takes about 3 seconds.
- **XQUTS:** one test, believed wrong: in the group for processors that offer `revalidation:lax`, it expects `XUST0026` (lax revalidation not supported) from its first state and a result from its second. See [XQUTS](xquts.md).
- **XSLT:** 170 visible and 17 holdout tests. `accumulator-073` is believed wrong: it expects accumulator values on the initial match selection, though its initial mode names no accumulators in `use-accumulators`, so none apply (section 18.2.2) and Urdr raises `XTDE3362`. The largest groups:
  - streamability errors the analysis does not raise yet (`XTSE3430`);
  - schemas with features the validator does not read yet (`import-schema`, `validation`);
  - namespace aliases and decimal formats in used packages (`use-package-101`, `-103`, `-108`).
- **XQFTTS:** 7 tests. Two use the suite's default stop-word list, which Urdr does not have. One expects `AIDS` not to stem to `AID`. Two search Chinese text, which Urdr does not cut into words. Two, `xquery-xpath-composability-queries-results-q9` and `q9b`, find a different set of books for a `window` with stemming. See [XQFTTS](xqftts.md).
