- `urdr-client`: a request may now take as long as the server needs. The
  client gave up when the server was silent for 30 seconds, so
  `urdr import` of 1 GB, `\backup` and long queries reported "no answer
  within 30 s" although the server finished the work. The limit now covers
  connecting and logging in only, as in the TypeScript client; a server that
  vanished is noticed by TCP keep-alive probes.
