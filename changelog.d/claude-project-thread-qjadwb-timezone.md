- `urdr-server`: the `timezone` setting (`--timezone`), a fixed offset such
  as `+01:00` that queries take as their implicit timezone; UTC by default
  (decision `implicit-timezone`).
- `urdr-http-api`: a query may ask for its own implicit timezone with
  `"timezone"`.
- `urdr-engine`: `Engine::with_implicit_timezone`,
  `QueryRequest::implicit_timezone` and `parse_timezone`.
