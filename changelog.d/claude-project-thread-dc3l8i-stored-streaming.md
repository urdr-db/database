- `urdr-engine`: transforms whose initial mode is `streamable="yes"` stream
  their source on the server, both documents stored in the database (read
  a few chunks at a time on one snapshot) and sent sources, instead of
  reading them whole (X-05).
- `urdr-nodestore`: `NodeStore::open_cursor` and `read_next` read a stored
  document a few chunks at a time, and `RecordEvents` turns its records
  into parser events (X-05).
- `urdr-xslt`: `Streamer::start` returns a `StreamRun` that takes parser
  events pushed one at a time (X-05).
