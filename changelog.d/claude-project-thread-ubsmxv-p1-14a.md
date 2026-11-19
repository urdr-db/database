- `urdr-index`: add the always-on path summary and path index, updated in
  the same transaction as the data; name queries such as `//lemma` merge
  the paths that end in the name (P1-14a).
- `urdr-catalog`: keep the path index up to date when documents are
  stored, replaced and deleted (P1-14a).
- `urdr-nodestore`: return the stored document from `store_xml_doc` and
  `store_events_doc`, and look up names by ID with `name_by_id` (P1-14a).
