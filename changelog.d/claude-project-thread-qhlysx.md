- `urdr-engine`: fix a rare `FODC0002 "… was not read before the query ran"` on a
  read-only `ft:search` over a collection or document while others write
  (production audit S0). The plan chooses the full-text index in one job and
  the documents are read in another; when the index stopped answering in
  between (a big document stored in batches defers the collection's indexes
  until its entries are added, or the index was dropped), the read now reads
  the documents whole and the nodes are searched directly. A collection that
  got a sub-collection in between is searched directly too, instead of
  missing the sub-collection's documents.
