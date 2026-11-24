- `urdr-index`: the path index keeps the path IDs each path expression
  matches until a new path appears, so a query no longer matches every
  known path again; exact lemma lookups through the server are about 20%
  faster, path lookups about 15%.
