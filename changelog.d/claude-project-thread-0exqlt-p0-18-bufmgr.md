- `urdr-bufmgr`: add the buffer manager: one memory slot per page ID
  (vmcache), clock eviction, optimistic reads with locked writes, and
  write-back only after the log is durable up to the page's LSN (P0-18).
