# Conformance exceptions

The goal for XPath, XQuery and XSLT is that every applicable test of the W3C suites passes (the maintainer, 25 Nov 2026). This page lists where Urdr is not there:

- what does not pass and why;
- where Urdr departs from the standard or from a test on purpose;
- which optional features it does not offer, so their tests do not apply.

Keep it current: a pull request that makes a listed test pass, or adds a departure, updates this page in the same change. Holdout tests are counted here, never named (see [QT3](qt3.md#holdout-split)).

## Where the suites stand

Measured on 28 Nov 2026, with every test case run (`--select all`) and a query free to use several threads (decision [`query-cores`](../decisions/query-cores.md); four on the machine that measured). Every test case of the five suites has the same outcome on one thread (`--cores 1`) and with the option off (`--cores 0`):

| Suite | Applicable | Pass | Fail | Not applicable |
|---|---:|---:|---:|---:|
| QT3, XQuery 3.1 | 31,631 | 31,630 | 1 | 190 |
| QT3, XPath 3.1 | 22,462 | 22,462 | 0 | 9,359 |
| XSLT 3.0 | 11,840 | 11,803 | 37 | 2,761 |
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
- **`some` and `every` over streamed nodes are accepted beyond the streamability rules** (section 19.10 again). The rules make a quantifier whose `in` expression selects streamed nodes free-ranging. Urdr accepts it when the `satisfies` test only inspects each node (its name and attributes). `streamable-100` to `-102` expect this; their catalog entries say themselves that the stylesheets are not streamable under the specification's rules. No test expects the `XTSE3430`.
- **A call to an `ascent` function is climbing unless its first argument is grounded.** Read literally, the rule for these calls (section 19.8.5) always gives a grounded call, which leaves its own last case without effect and lets a caller navigate down from an ancestor the function returned. Urdr reads the rule as its cases intend, so such a caller is `XTSE3430`, which `su-ascent-903` expects. See [xslt.md](../xslt.md).
- **`xsl:evaluate` reports `XTDE3160`** for a target expression with a static error, as the specification says. `evaluate-042` expects the expression's own `XPST0008`.
- **`xsl:use-package` picks the highest matching version.** The runner answers `package_version_resolution` accordingly, so the tests written for the lowest version do not apply.
- **`validate` also uses the schemas the host has loaded** (maintainer, 25 Nov 2026). The specification validates against the in-scope schema definitions only. Urdr looks in the host's schemas too when none of those declares the node, so `validate-as-107` passes without `import schema`. Names in the query still need the import. See decision [`validate-host-schemas`](../decisions/validate-host-schemas.md). Validation in a stylesheet searches the same schemas, which XSLT 3.0 allows (section 25.4), so that is no departure.
- **`xsl:number` keeps the digits of large integers** (maintainer, 26 Nov 2026; decision [`xsl-number-exact-integers`](../decisions/xsl-number-exact-integers.md)). Section 12.1 converts each value with `xs:integer(round(number($V)))`, and `fn:number` gives a double, which changes the digits of an integer past 2^53. Urdr takes an `xs:integer` as it is and rounds an `xs:decimal` as a decimal, as `number-0111` expects.
- **`fn:put` stores documents and elements only.** The XQUTS groups for comments, text, attributes and processing instructions do not apply. See [XQUTS](xquts.md).

## Where the standard leaves the answer open

A test is matched only where the specification allows its answer (maintainer, 28 Nov 2026; decision [`tests-against-the-standard`](../decisions/tests-against-the-standard.md)). These are the choices made that way. Their tests pass; a test that expects what the specification rules out is in the next section and stays failing.

- **Greek letters count the final sigma, unless the language is Greek** (maintainer, 28 Nov 2026; decision [`greek-numbering-final-sigma`](../decisions/greek-numbering-final-sigma.md)). The numbering sequences beyond the required ones are implementation-defined (XSLT 3.0, section 12.4). For the format token `α` Urdr counts the 25 code points α to ω, with `ς` as the 18th, as other processors do and `number-0901` and `-0902` expect. With `lang="el"` it is the alphabet of 24 letters, since `ς` is a form of σ and not a letter of its own. `number-0901` also asks for `letter-value="traditional"` and expects the alphabetic sequence; Urdr has no traditional Greek numerals (αʹ, βʹ, ... ιʹ, ιαʹ) yet and writes the alphabetic sequence too.
- **`xsl:try` with `rollback-output="no"` cannot take back what it wrote** (decision [`try-without-rollback`](../decisions/try-without-rollback.md)). Section 8.3.1 leaves it to the implementation whether such an `xsl:try` can catch an error after output, and gives `XTDE3530` when it cannot. In final output state Urdr raises `XTDE3530` once an instruction of the body has delivered output; before that, and in temporary output state, the error is caught (`try-033`).
- **An a.m./p.m. marker is not padded to the least width.** Functions and Operators 3.1 (section 9.8.4) says a processor should pad a value shorter than the least width of its picture. Urdr pads other names and leaves the marker as it is, so `[PNn,3-3]` gives `Am`, as `date-064` expects.
- **A timezone with a greatest width under four and no other format shows that many digits of the hours.** `[z,2-2]` gives `GMT-05`, and `GMT+05:30` when the minutes are not zero, as `format-date-017` expects; with a greatest width of four or more, or a least width alone, it is hours and minutes, as without a width (`format-date-016`). A comment in the test's own stylesheet says the normative text (section 9.8.4.6) does not settle what the width means there.

## Tests we believe are wrong

Urdr does what the specification says here. Each test is reported, not special-cased (`CLAUDE.md`).

- **`ST-Data001`** (QT3, static typing). It binds `/*`, whose static type is `element()`, to a variable of type `element(*, mc:mixedType)`. Under the static typing feature this is a type error (`XPTY0004`) before `fn:data` runs. The test expects `FOTY0012` from `fn:data`.
- **`package-021err` and `package-022err`** (XSLT). The used package declares a function named `me:function1#0`. The arity was added to the declaration as well as to `xsl:accept` when erratum E36 was applied. That name is not a valid QName, so Urdr raises `XTSE0020`. The tests expect `XTSE3050`.
- **`package-200`** (XSLT). It expects `XTSE3000` for an invalid package version range. `use-package-291` to `-294` expect `XTSE0020` for the same mistake, which Urdr raises.
- **`sx-MapExpr-007` and `si-fork-814`** (XSLT). A map constructor `map{...}` with two equal keys raises `XQDY0137`, as XPath 3.1 says (section 3.11.1.1). The tests expect `XTDE3365`, which XSLT 3.0 gives for duplicate keys in `xsl:map` only.
- **`key-070`** (XSLT). It expects `key('i', xs:double('NaN'))` to find nothing, the XSLT 2.0 rule (`eq`). XSLT 3.0 compares key values with `deep-equal` (section 20.2.2), under which `NaN` equals `NaN`, so Urdr finds the item.
- **`accumulator-073`** (XSLT). It expects accumulator values on the initial match selection, though its initial mode names no accumulators in `use-accumulators`, so none apply (section 18.2.2) and Urdr raises `XTDE3362`.
- **`stream-013`, `non-stream-013` and `si-result-document-024`** (XSLT). They expect `xs:untyped` for an element validated with `validation="lax"` that has no declaration. Section 25.4 gives it `xs:anyType`, which is what Urdr answers. A processor that is not schema-aware treats `lax` as `strip` and so answers `xs:untyped`; Urdr is schema-aware.
- **`strip-space-009`** (XSLT). The source is validated, and the stylesheet strips whitespace from `p` elements that sit below an element whose type has an assertion (`xs:assert`) about their length. The test expects that whitespace to stay. Section 4.4.2 keeps whitespace only in an element whose own type annotation is a simple type or a complex type with simple content; `p` is not validated at all (`processContents="skip"`), so its whitespace is stripped.
- **`sf-reverse-001`** (XSLT). It expects `reverse(...)/@id` in reverse order. A path expression returns its nodes in document order, so Urdr writes them in document order.
- **`type-functions-0101` and `-0401`** (XSLT). They expect typed values from the source document, but the catalog does not ask for the source to be validated (the other tests of the set have `validation="strict"`), so it is untyped.
- **`doe-0177a`** (XSLT). It expects the serialized result without the HTML5 `<!DOCTYPE html>` that the stylesheet's output declaration asks for; `doe-0176`, on the same stylesheet, accepts it.
- **`si-copy-117` and `si-copy-of-117`** (XSLT). An attribute copied with `type="xs:date"` has a value that is no date. The tests expect `XTTE1510`, the code for `validation="strict"`; validation by `type` fails with `XTTE1540` (section 25.4.2), which Urdr raises and other tests of the same sets expect for elements.
- **`streamable-147`** (XSLT). `xsl:source-document` with `validation="strict"` in a stylesheet that has `input-type-annotations="strip"`. The test expects the document's type annotations stripped. Section 18.1.1 says the presence of a `validation` attribute on `xsl:source-document` makes `input-type-annotations` have no effect on the document it reads (a note added to the Recommendation after the test was written), so Urdr keeps them.
- **`si-fork-953`** (XSLT). `xsl:for-each-group` with `group-by` and `xsl:sort`, as a child of `xsl:fork`, over streamed nodes. The test expects `XTSE3430`, and its description asks whether that should be an error. The streamability rules for `xsl:for-each-group` (section 19.8.4) make sorted groups roaming only when the instruction is not a child of `xsl:fork`, a condition the Recommendation added after the test was written. The stylesheet is guaranteed streamable, so Urdr runs it.
- **`su-shallow-descent-903`** (XSLT). A `shallow-descent` function whose body is `(1 to 5) ! $n`. The test expects `XTSE3430`. The body is striding and motionless, which the rules of the category allow (section 19.8.5), and the call consumes its argument once, so the stylesheet is guaranteed streamable and Urdr runs it.
- **`validation-0006`** (XSLT). `xsl:attribute` with `type="xs:integer"` and an empty value. The test expects `XTTE1555`, the code for a document whose IDs or IDREFs fail; Urdr raises `XTTE1540`.
- **`import-schema-137`** (XSLT). An element validated with `validation="strict"` has no declaration. The test expects `XTTE1510`; the code is `XTTE1512`, which Urdr raises. The catalog was corrected to accept `XTTE1512` in other tests of this kind in 2018, and not in this one.
- **`import-schema-203`** (XSLT). It expects the error code `XXXX9999`, a placeholder. Urdr raises `XTSE0220` for the wrong target namespace, as `import-schema-200` expects for the same mistake.
- **`match-208`, `match-209`, `as-3301` and `as-3401`** (XSLT). The source document is validated strictly and has `xs:ENTITY` and `xs:ENTITIES` attributes whose values name internal parsed entities. XML Schema asks for the names of unparsed entities (Part 2, section 3.4.12), so the document is not valid.
- **`validation-0201`** (XSLT). The expected serialization has another processor's indentation, which the specification leaves to the processor, and no `<!DOCTYPE html>`, which the XHTML method writes for HTML5.
- **`accumulator-038`** (XSLT). The initial template `main` is in an `xsl:package` and has no `visibility`, so it is private and cannot start a transformation (`XTDE0040`). `accumulator-039`, of the same shape, declares it public.
- **`base-uri-052`** (XSLT). The source is to be read with XInclude, which Urdr does not offer (maintainer, 28 Nov 2026; decision [`xinclude-not-offered`](../decisions/xinclude-not-offered.md)). With XInclude the test would still fail: for an included element that has an `xml:base` of its own it expects the base URI the Xerces parser gives, the attribute resolved against the including document. XInclude 1.0 (section 4.5.5) replaces the attribute with the element's base URI in the included document; the test's catalog entry quotes that sentence and notes that Xerces does otherwise.
- **`iterate-024`** (XSLT). The stylesheet has two errors: an unknown attribute (`XTSE0090`) and `xsl:on-completion` in the wrong place (`XTSE0010`). The test accepts only the second, and Urdr reports the first. A processor may report either. Reporting the second would take another pass over every stylesheet before the first error is raised, so this one is not matched.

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
- **XSLT:** 35 visible and 2 holdout tests. Of the visible ones, 33 are listed above as departures or as tests believed wrong. The others:
  - **The test's environment, not Urdr** (2): `unparsed-text-2002`, `-2003` (need the network). `docbook-001` passes since EXSLT's `exsl:document` is run as `xsl:result-document` (decision [`exsl-document`](../decisions/exsl-document.md)). `merge-097`, `-097s` and `-097sf` pass since a `file:` collection URI names a folder of files, with `select` for a file name pattern (decision [`folder-collections`](../decisions/folder-collections.md)); the catalog says itself that these URIs are another processor's form and not interoperable.
  - **Holdout tests** (2), by what they ask for and not by name:
    - one calls `fn:load-xquery-module` for a namespace no module has, without location hints, and expects `XQST0059` or `FOQM0006`. Functions and Operators 3.1 gives `FOQM0002` for a module that cannot be found, which Urdr raises. The maintainer let its source be read (28 Nov 2026), and it is a test believed wrong;
    - one, about `xsl:evaluate`, looks up `document()` with `fn:function-lookup` and reads a document from a web server, which the runner does not do (it needs the network, like the two `unparsed-text` tests above). The lookup itself works (decision `evaluate-function-lookup`); the test also accepts `XTDE3160`, which a lookup may not raise. Its source is not read.

    Two more pass since their sources were read with the maintainer's leave: one about `xsl:result-document`, since `item-separator="#absent"` is read as no separator, and one about `xsl:try` with `rollback-output="no"` (above). The other holdout tests stay unread.
- **XQFTTS:** 7 tests. Two use the suite's default stop-word list, which Urdr does not have. One expects `AIDS` not to stem to `AID`. Two search Chinese text, which Urdr does not cut into words. Two, `xquery-xpath-composability-queries-results-q9` and `q9b`, find a different set of books for a `window` with stemming. See [XQFTTS](xqftts.md).
