- `urdr-engine`: making a backup, and restoring or copying one, works on
  Windows: their files are flushed through a handle opened for writing, as
  Windows requires, instead of failing with "Access is denied".
