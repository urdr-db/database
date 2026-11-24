- `urdr-bufmgr`: writing back pages no longer copies a page that was evicted
  or freed while the write waited for another page. Its memory had already
  been handed back, which on Windows crashed the process with an access
  violation; elsewhere the stale copy was read and then left out.
