- `urdr-nodestore`, `urdr-index`: a document can be stored a batch of
  records at a time (`StreamParser`, `NodeStore::write_doc`), with its
  path index entries sorted in a bounded amount of memory
  (`PathIndex::entries`), writing the same chunks and entries as a store
  of the whole document. Not used by the server yet.
