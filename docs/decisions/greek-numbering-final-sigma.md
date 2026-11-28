# Greek letters count the final sigma, unless the language is Greek

Taken on 28 Nov 2026, from the maintainer's answer on a decision card
("Yes, unless lang is Greek").

- **Choice.** The format token `α` numbers with the 25 code points from
  α (U+03B1) to ω (U+03C9), the final sigma `ς` among them: 17 is `ρ`,
  18 is `ς`, 19 is `σ`, 25 is `ω` and 26 is `αα`. When the language is
  Greek (`lang` on `xsl:number`, the third argument of
  `fn:format-integer`: `el`, `ell`, `gre` or `grc`, with or without a
  region) the sequence is the alphabet of 24 letters, without `ς`: 18 is
  `σ`, 24 is `ω` and 25 is `αα`. The upper-case token `Α` has 24 letters
  either way; there is no upper-case final sigma.
- **What the Recommendation says.** The numbering sequences beyond the
  required ones are implementation-defined (XSLT 3.0, section 12.4;
  Functions and Operators 3.1, section 4.6.1). Either answer conforms.
- **Why.** `ς` is a form of σ at the end of a word, not a letter of its
  own, so a Greek reader does not expect it in a list. Other processors
  count through the code points all the same, the XSLT 3.0 test suite
  expects that (`number-0901`, `number-0902`), and a stylesheet moved
  from another processor then numbers as it did. A stylesheet that
  says its numbers are Greek gets the real alphabet.
- **Not offered.** `letter-value="traditional"` with `α` writes the
  alphabetic sequence. Urdr has no traditional Greek numerals (αʹ, βʹ,
  ... ιʹ, ιαʹ) yet.
- Rejected: the 24 letters always. It is the alphabet, and it is what
  Urdr did; it fails the two tests and numbers differently from other
  processors. Also rejected: the 25 code points always, which leaves a
  Greek document no way to the alphabet.
