- `urdr-engine`: a query that can no longer read a document it holds, for
  example because its database was dropped, no longer writes files with
  `file:write` and its relatives before it ends with the error. Such a file
  lacked the documents that could not be read, and replaced what was there.
