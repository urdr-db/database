# Implicit timezone

Taken on 20 Nov 2026, for work package P1-05 (c).

Queries take UTC as the implicit timezone: a date or time written without a
timezone is read as UTC when it is compared with, or subtracted from, one
that has a timezone, and `fn:current-dateTime` reports UTC. The same query
then gives the same answer on every machine and across daylight-saving
changes. The timezone is configurable as a fixed offset such as `+01:00`
(not a place name such as `Europe/Prague`, which would need a timezone
database): the server setting `timezone` (`--timezone`), the `timezone`
member of an HTTP query, and `Engine::with_implicit_timezone` and
`QueryRequest::implicit_timezone` for programs that embed Urdr. A fixed
offset does not follow daylight saving; a place name can be added later
without changing what offsets mean.
