# Dates, times and durations

Work package P1-05, family (c). The values and their lexical forms live in
`urdr-xdm` and `urdr-xsd-types` (see [xsd-types.md](xsd-types.md)); this page
covers what queries can do with them.

## The idea in plain words

A **date or time** is a point on the calendar or the clock, such as
`xs:date('2026-11-20')` or `xs:time('18:20:00+01:00')`. A **duration** is a
length of time, such as `xs:dayTimeDuration('PT1H30M')` (one and a half
hours). There are two kinds of duration because months are not a fixed
length: `xs:yearMonthDuration` counts whole months (`P1Y2M`), and
`xs:dayTimeDuration` counts days, hours, minutes and seconds (`P3DT4H`).
Adding "one month" to 31 January has to land somewhere, and XQuery says it
lands on the last day of February; adding "30 days" is plain counting.

A value may carry a **timezone** (`Z`, `+01:00`) or not. When a value
without one has to be compared with, or subtracted from, a value with one,
the query uses the **implicit timezone**: UTC unless the host sets another
(decision `implicit-timezone`).

## Arithmetic

`urdr_xq_functions::ops::arithmetic_with_timezone` hands any operand that is
a date, time or duration to the `temporal` module, which implements
Functions and Operators 3.1 sections 8.2 and 9.7:

| Expression | Result |
| --- | --- |
| duration `+`/`-` duration (same kind) | duration |
| duration `*` number, number `*` duration, duration `div` number | duration, rounded to the nearest month or nanosecond |
| duration `div` duration (same kind) | `xs:decimal` |
| `xs:dateTime`/`xs:date` `+`/`-` `xs:yearMonthDuration` | same type; a day past the end of the month becomes its last day |
| `xs:dateTime`/`xs:date`/`xs:time` `+`/`-` `xs:dayTimeDuration` | same type; times wrap round midnight |
| `xs:dateTime - xs:dateTime`, `xs:date - xs:date`, `xs:time - xs:time` | `xs:dayTimeDuration` |

`xs:duration` itself takes no arithmetic, and unary minus is for numbers
only (`XPTY0004`). Numbers multiplying or dividing a duration are read as
the shortest decimal that gives the same double, so `P2Y11M * 2.3` is
`P6Y9M` as the specification's example says. Errors: `FODT0001` for a date
out of range, `FODT0002` for a duration out of range or division by zero,
`FOCA0005` for NaN, `FOAR0001` for division by a zero-length duration.
Exact quotients of two durations keep 18 decimal digits, like other
`xs:decimal` division.

## Functions

`builtins/datetime.rs` implements:

- components of durations: `fn:years-from-duration` to
  `fn:seconds-from-duration`;
- components of dates and times: `fn:year-from-dateTime`,
  `fn:month-from-date`, `fn:hours-from-time`, `fn:timezone-from-date` and
  the rest of that family;
- `fn:adjust-dateTime-to-timezone`, `fn:adjust-date-to-timezone` and
  `fn:adjust-time-to-timezone` (`FODT0003` for a timezone that is not a
  whole number of minutes within ±14 hours);
- `fn:dateTime($date, $time)` (`FORG0008` when their timezones differ);
- `fn:current-dateTime`, `fn:current-date`, `fn:current-time` and
  `fn:implicit-timezone`.

The current date and time is fixed for a query, as the specification
requires: `DynamicContext::current_datetime` supplies it, or, when that is
`None`, the evaluator reads the system clock once as the query starts. It is
given in the implicit timezone.

`fn:format-date`, `fn:format-time`, `fn:format-dateTime` and
`fn:parse-ietf-date` follow in a later pull request.
