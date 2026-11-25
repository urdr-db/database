- `urdr-xslt`: stream documents through stylesheets in bounded memory
  (X-05, decision `xslt-streaming-executor`). `stream::Streamer` runs a
  streamable mode over parser events: template rules run on the shared
  engine against a small tree of each node and its ancestors, rules that
  apply templates to the children stream them, other rules read their
  node whole, and built-in rules copy or skip events directly. A 1 GB
  document streams with a peak of under 10 MB.
- `urdr-qt3-runner`: the XSLT runner offers `streaming`, runs streamed
  sources from an initial mode through the streaming executor, and runs
  the tests that need `streaming-fallback` without the streamability
  analysis (X-05).
