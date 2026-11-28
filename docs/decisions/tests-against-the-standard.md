# A test is matched only where the standard allows its answer

Taken on 28 Nov 2026, from the maintainer's answer on a decision card
("Only where the standard allows").

- **Choice.** When a conformance test expects something other than what
  Urdr does, Urdr changes only if the specification allows the test's
  answer: where the behaviour is implementation-defined or
  implementation-dependent, or where the text can be read both ways. A
  test that expects what the specification rules out stays failing and
  is listed under "Tests we believe are wrong" in
  [conformance exceptions](../testing/conformance-exceptions.md).
- **Why.** A stylesheet or query written to the specification must run
  the same on Urdr as the specification says. Matching a wrong test
  would break that for the sake of a count. Where the specification
  leaves the answer open, agreeing with the test suite and with other
  processors costs nothing and helps a stylesheet moved from one of
  them.
- **Applied on that day** (XSLT 3.0 suite, 11,794 to 11,799 of 11,840):
  - Greek letters count the final sigma unless the language is Greek
    ([`greek-numbering-final-sigma`](greek-numbering-final-sigma.md));
  - `xsl:try` with `rollback-output="no"` raises `XTDE3530` after output
    ([`try-without-rollback`](try-without-rollback.md));
  - an a.m./p.m. marker shorter than the least width of its picture is
    not padded (`[PNn,3-3]` gives `Am`): Functions and Operators 3.1,
    section 9.8.4, says a processor should pad and does not require it
    (`date-064`). Other names are padded as before;
  - a timezone with a greatest width under four and no other format,
    as in `[z,2-2]`, shows the hours with that many digits, and the
    minutes when they are not zero (`GMT-05`, `GMT+05:30`): section
    9.8.4.6 does not say what the width means there
    (`format-date-017`). A greatest width is what asks for a shorter
    form, as for other components; from four on, and with a least
    width alone, it is hours and minutes, as without a width
    (`format-date-016`).
- **Not matched, though the standard would allow it.** `iterate-024`
  has two static errors and accepts only one of them. A processor may
  report either. Urdr reports the one that comes first in the
  stylesheet; reporting the other would take a second pass over every
  stylesheet before the first error is raised.
- **Hidden tests.** The maintainer let the sources of two failing
  holdout tests be read for this. One now passes; the other expects
  what the specification rules out and stays failing. The remaining
  holdout tests stay unread.
- Rejected: matching every test, and matching none beyond the
  specification's own words.
