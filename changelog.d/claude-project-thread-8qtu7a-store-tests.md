- `urdr-bufmgr`: a write whose index page another task split first no
  longer fails with "page is full with fewer than two entries", and
  allocating or freeing a page no longer fails while another task loads
  the page that had its number before. The server runs one job at a time
  for each database, so it could not meet these (P0-18, P0-18b).
- `urdr-nodestore`: new tests store every document of the W3C XML
  conformance suite and read it back, and run several writers and readers
  at once in the crash simulator (P1-12, #634).
- `urdr-sim`: a task that keeps yielding no longer holds up timers, so
  tasks waiting for the simulated disk go on beside it (P0-04).
