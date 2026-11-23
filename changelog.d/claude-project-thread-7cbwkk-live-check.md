- `urdr-studio`: query tabs mark syntax and static errors a moment after
  typing stops, by asking the server to explain the query, with plain
  words for common slips and a hint when `ft:search` is given an element
  as its query (decision `live-query-check`). Checks wait longer when the
  server is slow, cancel when the text changes, and stay out of Logs.
