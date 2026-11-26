# `xsl:number` keeps large integers exact

Taken on 26 Nov 2026, from the maintainer's answer on a decision card
("Keep integers exact").

- **Choice.** A number given to `xsl:number` with `value` is taken as
  it is when it is an `xs:integer`, and rounded as a decimal when it is
  an `xs:decimal`. Strings, untyped values and doubles are converted as
  the specification says, with `xs:integer(round(number($V)))`.
- **Why.** XSLT 3.0, section 12.1, converts every value with
  `xs:integer(round(number($V)))`. `fn:number` gives an `xs:double`,
  which cannot hold every integer past 2^53, so an exact integer such
  as 9007199254740993 would be written with other digits than it has.
  The XSLT 3.0 test suite expects the exact digits (`number-0111`),
  and no stylesheet gains from the loss.
- **Where it differs from the specification.** Only for `xs:integer`
  and `xs:decimal` values whose digits a double cannot keep; every
  other value gives the same number either way.
  [Conformance exceptions](../testing/conformance-exceptions.md) lists
  it as a departure.
- Rejected: converting through `fn:number` as written and listing
  `number-0111` as a test believed wrong.
