- `urdr-engine`: a database just created or restored, and the small settings
  files (opened folders, kept limits, downloaded schemas), survive a power cut
  once acknowledged: the folder is synced after each rename (production
  readiness audit).
- `docs`: the server guide no longer says HTTP API requests are left out of
  the request log; they are logged like Ratatoskr requests.
