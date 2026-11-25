- `urdr-xq-update`: `declare revalidation strict` and `lax` revalidate
  each tree an update list changes (`upd:revalidate`); an invalid tree
  raises `XQDY0027` and nothing changes. `urdr-xq-exec` records the mode
  in the list (`PendingUpdates::set_revalidation`), validating as
  `validate strict` or `lax` would. `urdr-engine`: stored documents are
  checked the same way before they are saved, and stay untyped.
  `urdr-xq-analyze` no longer raises `XUST0026` (decision
  `update-revalidation`, X-05).
