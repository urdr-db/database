- `urdr-nodestore`, `urdr-index`: a document can be stored a batch of
  records at a time (`StreamParser`, `NodeStore::write_doc`), with its
  path index entries sorted in a bounded amount of memory
  (`PathIndex::entries`), writing the same chunks and entries as a store
  of the whole document. Not used by the server yet.
- `urdr-index`: value index entries of a document stored in batches are
  collected the same way (`ValueIndex::entries`), with the document's
  text kept in memory up to 32 MB and in a file beyond that.
