- `urdr-engine`, `urdr-index`: a query that sorts an index lookup's hits
  by their own value and keeps the first N, such as the comparison's
  "first 50 lemmas starting with a prefix in Czech order", now sorts the
  hits by the values the value index holds and reads only those N. At
  100 MB its p99 drops from 3.3 s to about 80 ms. New
  `ValueIndex::eq_valued` and `starts_with_valued` return each hit's
  whole value where the index holds it.
