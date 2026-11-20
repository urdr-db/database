# Implicit timezone

Taken on 20 Nov 2026, for work package P1-05 (c).

Queries take UTC as the implicit timezone: a date or time written without a
timezone is read as UTC when it is compared with, or subtracted from, one
that has a timezone, and `fn:current-dateTime` reports UTC. The same query
then gives the same answer on every machine and across daylight-saving
changes. The timezone will be configurable: a server setting and a
per-query option, both defaulting to UTC. The embedding API already has it
as `DynamicContext::implicit_timezone`.
