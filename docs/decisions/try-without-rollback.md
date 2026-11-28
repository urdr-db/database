# `xsl:try` with `rollback-output="no"` cannot take back what it wrote

Taken on 28 Nov 2026, under the maintainer's rule of that day to match a
test where the standard allows the answer
([`tests-against-the-standard`](tests-against-the-standard.md)).

- **Choice.** With `rollback-output="no"`, in final output state, what
  an instruction in the body of the `xsl:try` delivers counts as written
  when that instruction ends. An error in a later instruction that an
  `xsl:catch` of this `xsl:try` would catch cannot be recovered from: it
  is raised as `XTDE3530`. The message names the error it stands for,
  and `$err:value` is that error's value. An `xsl:try` further out can
  catch `XTDE3530`.
- **When the error is still caught.**
  - Nothing was written yet: the instructions before the failing one
    delivered nothing, or the error is in the first instruction that
    delivers anything, however much that instruction had made.
  - The `xsl:try` is in temporary output state: in a variable, a
    function, or a template called from one of them. Its result is held
    as a value and can be dropped.
  - The `xsl:try` has `select`, or its body has `xsl:on-empty` or
    `xsl:on-non-empty`, which look at the whole result before any of it
    is delivered.
  - `rollback-output="yes"`, the default: the result is undone, as
    before.
- **Errors the clauses do not name** pass as they are, written output or
  not.
- **What the Recommendation says.** Section 8.3.1: with
  `rollback-output="no"` a processor need not be able to undo the output
  of the `xsl:try`; "it is implementation-dependent whether the catch
  succeeds", and where it cannot recover the error is `XTDE3530`. Both
  catching and `XTDE3530` conform. The XSLT 3.0 test suite has a test
  that expects `XTDE3530` after output and `try-033`, which expects the
  catch when nothing was written; both pass.
- **Why.** `rollback-output="no"` tells the processor that it may hand
  the output on without keeping it. A stylesheet that says so and then
  catches an error after output would give a result that depends on how
  much the processor happened to keep. The rule above depends only on
  the stylesheet: an instruction of the body either ended or did not.
- **What it does not do.** Urdr still holds the result of the `xsl:try`
  in memory until it ends; the attribute changes which errors can be
  caught, not how much memory a run takes.
- **How.** The generator writes the body of such an `xsl:try` so that
  each instruction knows whether one before it delivered anything
  (`committed_constructor` in `urdr-xslt`'s `generate.rs`). An error a
  clause would catch, after output, is raised again under a name of the
  generator's, and a first catch clause turns that into `XTDE3530`. A
  flag in the tunnel parameters says whether the output state is
  temporary, so a template called from a variable catches as before.
- Rejected: catching always, which is what Urdr did. It conforms, fails
  the test that expects `XTDE3530`, and makes the attribute mean
  nothing.
