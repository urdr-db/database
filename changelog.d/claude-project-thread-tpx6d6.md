- `urdr-bufmgr`: a B+tree page is checked in full once for each version
  of its bytes instead of on every access (decision `page-check-once`,
  item W1 of the performance review of 25 Nov 2026). The buffer manager
  keeps a checked mark per page (`BufferManager::read_checked`,
  `PageWrite::is_checked` and `mark_checked`) that every change to the
  page clears; `Trees::node_checks` counts the full checks. A put or
  delete now runs one check where it ran one per tree level plus three;
  reads of unchanged pages run none. In the 5 MB dictionary workload,
  storing documents takes 14% fewer instructions and the whole run (load,
  lookups, single saves) 10% fewer; wall-clock time at 30 MB stays within
  its run-to-run noise.
- `urdr-storage-page`: `NodeRef::from_checked_bytes` and
  `Node::open_checked_bytes` view a page that already passed the check.
  A read-only node view no longer panics on bytes that would fail it.
