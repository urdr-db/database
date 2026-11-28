# XInclude is not offered

Taken on 28 Nov 2026, from the maintainer's answer on a decision card
("Skip XInclude").

- **Choice.** Urdr does not process XInclude: an `xi:include` element
  in a document that is loaded, sent or read stays an element.
- **Why it came up.** One test of the XSLT 3.0 suite, `base-uri-052`,
  reads its source with XInclude. The maintainer had chosen to build
  the extras the remaining tests need; on reading the test it turned
  out that no XInclude that follows the Recommendation makes it pass.
  For an included element with an `xml:base` of its own, the test
  expects that attribute kept and resolved against the including
  document, which is what the Xerces parser does. XInclude 1.0
  (section 4.5.5, base URI fixup) says the attribute is replaced by one
  that holds the element's base URI in the included document. The
  test's catalog entry quotes that sentence and notes the difference.
- **So.** Building XInclude would gain no test, and matching Xerces
  would go against the rule to match a test only where the standard
  allows its answer
  ([`tests-against-the-standard`](tests-against-the-standard.md)). The
  test is listed as believed wrong.
- **Cost avoided.** XInclude would be an option of loading and of every
  tool (a protocol field, the shell, both clients, Studio, HTTP), and it
  reads further files while parsing, which the sandbox would have to
  rule on.
- **Later.** If users ask for XInclude it can be added, following the
  Recommendation; this decision is about the test, not against the
  feature.
