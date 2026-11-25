# XSD atomic types and casting

`urdr-xsd-types` gives the atomic values of `urdr-xdm` their XML Schema
meaning. Every value in a query, such as `1`, `'a'` or
`xs:date('2024-01-01')`, has a type from XML Schema, and the type decides
which strings are allowed, how the value prints, how it converts to other
types and how it compares with other values. The crate implements all the
built-in primitive and derived types that XPath 3.1 uses, following XML
Schema 1.1 where the two versions differ (decision D15).

## What the crate does

| Function | Purpose |
|---|---|
| `parse(ty, s, prefixes)` | Reads a string as a value of `ty`. Whitespace is first handled the way the type asks (kept, turned into spaces, or collapsed), then the string is checked against the type's syntax and facets, such as the range of `xs:byte`. |
| `to_string(v)` | The value's string form: the canonical form from XML Schema, except for `xs:double` and `xs:float`, which print the way XPath requires (`1.0E6`, `INF`, `-0`). |
| `cast(v, ty, prefixes)`, `castable` | The casting table of *Functions and Operators 3.1*, section 19: what `$v cast as ty` and `castable as` do. |
| `compare(a, b, op, tz)` | The value comparisons `eq`, `ne`, `lt`, `le`, `gt` and `ge`. `tz` is the implicit timezone, used for dates and times written without one. |

`prefixes` resolves namespace prefixes when a string becomes an
`xs:QName`; `NoPrefixes` resolves none.

`xs:decimal` keeps every digit, so a double or float cast to it gives
the exact value of the binary number: `0.1e0 cast as xs:decimal` is
`0.1000000000000000055511151231257827021181583404541015625`.

## Error codes

| Code | When |
|---|---|
| `FORG0001` | The string is not a valid value of the type, or breaks a facet (`'256' cast as xs:unsignedByte`). |
| `FODT0001` | A date is well formed but its year is too large to hold, or date arithmetic overflows. |
| `FODT0002` | A duration is too large to hold. |
| `FOCA0002` | `NaN` or `INF` cast to `xs:decimal` or `xs:integer`. |
| `FONS0004` | A QName prefix is not bound. |
| `XPTY0117` | An untyped value where a function expects an `xs:QName` or `xs:NOTATION`; the evaluator raises it. |
| `XPTY0004` | The cast or comparison is not allowed between these types, such as `xs:date` to `xs:integer`, or ordering `xs:duration` values. |

## Choices worth knowing

- Year `0000` exists and means 1 BCE, as in XML Schema 1.1. `-0001` is 2 BCE.
- `24:00:00` is accepted in `xs:dateTime` and `xs:time` and means midnight
  at the end of the day, so `2024-02-29T24:00:00` becomes
  `2024-03-01T00:00:00`.
- Years are held in 32 bits: roughly two billion years either way.
- `xs:dateTimeStamp` requires a timezone.

## Testing

`tests/qt3_cast.rs` runs the QT3 sets `prod-CastExpr*` and the `op-*`
comparison sets through a small evaluator that knows only literals,
casts, comparisons and a handful of functions. Tests it cannot evaluate
are counted but not failed. All 5,081 evaluable tests pass; the work
package asks for 90%.
