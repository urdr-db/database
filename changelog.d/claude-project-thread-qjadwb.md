- `urdr-xq-functions`: arithmetic on dates, times and durations, the date and
  duration component functions, timezone adjustment, `fn:dateTime` and the
  current date and time (P1-05 c).
- `urdr-xq-exec`: `DynamicContext::current_datetime`, fixed for a whole query;
  UTC stays the implicit timezone (decision `implicit-timezone`).
- `urdr-xq-functions`: `fn:format-date`, `fn:format-time`,
  `fn:format-dateTime` with English, Czech and German names (decision
  `format-date-languages`), `fn:format-integer`, and `fn:parse-ietf-date`
  (P1-05 c).
