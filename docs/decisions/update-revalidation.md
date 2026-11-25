# Updates revalidate in memory and check stored documents

Taken on 25 Nov 2026 for work package X-05, after Martin chose to offer
`declare revalidation strict` and `lax`, which the schema track had left
out (`docs/work-packages/schema.md`).

XQuery Update 3.0 lets a query say how the trees it changes are
validated again once its updates are applied (`upd:revalidate`): `skip`
(the default) leaves the types `upd:removeType` left, `strict` and `lax`
validate each changed tree afresh. Urdr offers all three:

- **In-memory trees** (documents a query validated, the copies of
  `copy … modify`, and the documents a host such as the XQUTS runner
  validates) are revalidated as `validate strict` or `validate lax`
  would validate them, against the in-scope schema definitions and the
  host's validation schemas. The new version keeps the types validation
  gives it. A tree that is not valid raises `XQDY0027`, and the whole
  update list changes nothing; under `strict`, a tree whose element no
  schema declares raises `XQDY0084`.
- **Stored documents** keep no type annotations (SA-D2). Under `strict`
  or `lax` the engine still validates each document's new version before
  it saves anything, and an invalid one fails the update with
  `XQDY0027`; the document is then stored as it is, untyped. So the mode
  works as a validity check on store.

The evaluator records the mode of the module that makes the first
update primitive in the pending update list
(`PendingUpdates::set_revalidation`), as a function that validates one
tree, so `urdr-xq-update` needs no schema code of its own.

The alternative Martin did not take was to keep `skip` only and list
`strict` and `lax` as an exception (41 XQUTS tests), or to offer them
only for in-memory trees and keep raising `XUST0026` for stored
documents.
