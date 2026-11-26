# Result documents finished inside `xsl:try` stay

Taken on 26 Nov 2026, from the maintainer's answer on a decision card
("Keep the finished documents").

- **Choice.** When an error inside `xsl:try` is caught, the output the
  `xsl:try` had written to its own result is undone, as XSLT 3.0
  requires. A result document that an `xsl:result-document` inside the
  `xsl:try` had finished before the error stays: it is among the results
  of the transformation as if no error had come. The result document
  that was being written when the error came is dropped.
- **What the Recommendation says.** Section 8.3: when the body of
  `xsl:try` runs `xsl:result-document` and then fails with an error that
  is caught, "it is implementation-dependent whether these instructions
  have any externally visible effect. The processor is not required to
  roll back any changes made by these instructions." Either answer
  conforms. The XSLT 3.0 test suite expects the finished document
  (`try-022`).
- **The URI stays taken.** A second result document with the URI of one
  that is finished is `XTDE1490`, and the error is raised where the
  second `xsl:result-document` stands, so an `xsl:catch` around it sees
  it (`try-021`). This holds for a document kept from a failed `xsl:try`
  as for any other.
- **How.** A value cannot carry a result document past a `catch`: the
  error drops what the `try` had evaluated. The evaluator therefore
  keeps a list for the run. `urdr:result-document($uri, $result)` notes
  a finished result document and refuses a URI that is taken;
  `urdr:result-documents()` gives what was noted
  ([functions](../guide/functions.md#result-documents-that-outlive-a-caught-error-urdrresult-document)).
- **Stylesheets.** A stylesheet with both `xsl:result-document` and
  `xsl:try` passes each finished result document through
  `urdr:result-document` and ends by handing over
  `urdr:result-documents()`, from which the transformation adds the
  documents a caught error dropped from the result
  ([how stylesheets run](../xslt.md)). Other stylesheets do not use the
  functions: nothing can drop their result documents, and two with one
  URI are found when the transformation ends.
- Rejected: rolling the result documents back with the rest, so that a
  caught error leaves nothing behind. It is easier to reason about, and
  it is what Urdr did; it fails `try-022`.
