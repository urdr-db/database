- `urdr-engine`: test that a database written by the 0.3.1 release, with a
  range index, a full-text index, a binary resource and replaced and deleted
  documents, opens with all of it, and that `urdr upgrade --check` and
  `urdr upgrade` handle its data directory (PR-01).
