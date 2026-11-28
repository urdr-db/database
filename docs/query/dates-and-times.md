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
the query uses the **implicit timezone**: UTC unless the server's
`timezone` setting or the query's own `timezone` option says otherwise, as
a fixed offset such as `+01:00` (decision `implicit-timezone`).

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
`P6Y9M` as the specification's example says. Years go up to
`DateTime::MAX_YEAR`, 4,294,967,295 (2^32 - 1) either side of year zero, so
every instant fits in 64-bit seconds; the XSLT 3.0 tests assume later years
are not supported. Errors: `FODT0001` for a date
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
`None`, the evaluator reads the system clock the first time the query asks for
it, and every later call returns the same value. A query that never asks never
reads the clock. It is given in the implicit timezone.

A stylesheet gets the same through `TransformOptions::current_datetime` in
`urdr-xslt`.

WebAssembly in a browser (`wasm32-unknown-unknown`) has no clock that Rust's
standard library can read. There the host must supply the time, or
`fn:current-dateTime` and its relatives fail with `urdr:NIMP0001`. Queries that
do not ask for the time are unaffected.

## Formatting

`builtins/format_datetime.rs` implements `fn:format-date`,
`fn:format-time` and `fn:format-dateTime` (F&O 3.1, section 9.8), and
`builtins/picture.rs` the number formats they share with
`fn:format-integer` (section 4.6.1).

A picture string mixes literal text with markers in square brackets. Each
marker names a component and says how to show it:

| Picture | 2026-11-20 gives |
| --- | --- |
| `[D1o] [MNn] [Y]` | 20th November 2026 |
| `[FNn], [D01]/[M01]/[Y01]` | Friday, 20/11/26 |
| `[Dwo] [MNn,3-3]` | twentieth Nov |
| `[D]. [Mn] [Y]` with language `cs` | 20. listopadu 2026 |

Components: `Y` year, `M` month, `D` day, `d` day of the year, `F` day of
the week, `W` ISO week of the year, `w` week of the month, `H` and `h`
hour, `P` am/pm, `m` minute, `s` second, `f` fraction of a second, `Z` and
`z` timezone, `C` calendar, `E` era. Presentations: digit patterns in any
Unicode digit family (`01`, `#,##0`, `١`), `a`/`A` letters, `i`/`I` Roman
numerals, `w`/`W`/`Ww` words, `n`/`N`/`Nn` names, `o` for ordinals, and
a width such as `,3-3`.

A name shorter than the least width is padded with spaces (`[MNn,6-9]`
gives `May   `). The a.m./p.m. marker is not: `[PNn,3-3]` gives `Am`.
A timezone with a greatest width under four and no other format shows
that many digits of the hours, and the minutes when they are not zero:
`[z,2-2]` gives `GMT-05` and `GMT+05:30`, `[z,1-1]` gives `GMT-5`. With a
greatest width of four or more, or a least width alone, it is hours and
minutes, as `[z]` alone (`[z,2-6]` gives `GMT-05:00`). The specification
leaves both open (decision `tests-against-the-standard`).

`fn:format-integer` spells numbers in English, German, French and Italian
(`format-integer(2, 'Ww;o', 'fr')` is `Deuxième`); another language falls
back to English. German numbers of a million and more are written with
separate words (`zwei Millionen einhundert...`), and an Italian ordinal
also takes a CLDR rule set name (`;o(%spellout-ordinal-feminine)` gives
`prima`). The token `一` writes Japanese kanji numerals (二千二十五),
up to 10^16, after which it falls back to digits. The token `α` counts
the 25 code points from α to ω, the final sigma `ς` among them (18 is
`ς`), as other processors do; with a Greek language (`el`) it is the
alphabet of 24 letters (18 is `σ`). The same holds for `xsl:number`
(decision `greek-numbering-final-sigma`).

A token that is a numbered Unicode symbol for one selects that symbol
sequence, with zero where Unicode has a symbol for it: circled digits `①`
(⓪ to ㊿), parenthesized `⑴`, with a full stop `⒈` or comma `🄂`, the
dingbats `❶`, `➀` and `➊`, double-circled `⓵`, the ideographs `㈠` and
`㊀`, and the Aegean, Coptic epact, Rumi, Brahmi, Sinhala archaic,
counting-rod and Mende Kikakui digits. A number the sequence has no symbol
for is written in ASCII digits.

Names come in English, Czech and German (decision `format-date-languages`);
another language falls back to English and the result starts with
`[Language: en]`. Only the Gregorian calendar is offered: `AD` and `ISO`
are accepted, the other calendars the specification names fall back to it
with `[Calendar: AD]`, and an unknown name is `FOFD1340`.

The `$place` argument (`builtins/time_zones.rs`) takes an IANA timezone
name or a country code. A timezone name such as `America/New_York` moves
a value with a timezone to the local time there, so `[H00]:[m00] [ZN]`
of `12:00:00-10:00` in winter gives `17:00 EST`. A country code such as
`us` only names the timezone: `[ZN]` gives the name of that country's
zone with the value's offset at that moment (`EST` in January, `CDT` in
July for `-05:00`), or of any zone Urdr knows with it (`IST` for
`+05:30`), or the offset when none fits. Timezone names are looked up
in the IANA timezone database that Urdr carries (through the `jiff`
crate, so the answer does not depend on the host's files), which knows
every zone and its daylight-saving rules through history, in both
hemispheres (`Australia/Sydney` gives `AEDT` in January). Country codes
choose among a short table of zones: those of the United States, the
United Kingdom, the larger countries of the European Union, India, China
and Japan. A time of day without a date is in standard time. A place Urdr
does not know changes nothing. Errors: `FOFD1340` for a picture
that is not valid, `FOFD1350` for a component the value does not have
(`[H]` on a date), `FODF1310` for a bad `fn:format-integer` picture.

## Parsing IETF dates

`fn:parse-ietf-date` (`builtins/ietf_date.rs`, F&O 3.1 section 9.9.1)
reads the dates of HTTP and e-mail headers, such as
`Wed, 06 Jun 1994 07:29:35 GMT` or `Sun Nov 6 08:49:37 1994`, and returns
an `xs:dateTime` in UTC. Two-digit years mean 19xx; a missing timezone
means UTC. Input that does not follow the grammar, or names a date that
does not exist, is `FORG0010`.
