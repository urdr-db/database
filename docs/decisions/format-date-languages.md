# Format-date languages

Taken on 20 Nov 2026, for work package P1-05 (c).

`fn:format-date`, `fn:format-time` and `fn:format-dateTime` spell month,
weekday, half-day and era names in English, Czech and German, from small
tables built into Urdr. Czech month names take the genitive ("20. listopadu")
when a day marker comes before the month in the picture, and the nominative
("listopad 2026") otherwise. Numbers in words (`[Dw]`, `fn:format-integer`)
come in English and German; Czech falls back to English words. Any other
language falls back to English and the result starts with `[Language: en]`,
as the specification asks. Full locale data (ICU4X) can replace the tables
later if more languages are needed.
