- `urdr-txn`: a database folder that is moved or copied after a crash in the
  last moment of a compaction opens again. The compacted copy is now looked
  for inside the folder; before, it was looked for at the folder's old path,
  after the old log had been deleted. If the copy is missing, opening the
  database fails and changes nothing.
