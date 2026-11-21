# Best hits first

Taken on 21 Nov 2026 by the maintainer, for the performance work after
the comparison with BaseX (decision `database-comparison`), where
Urdr's phrase lookup had a p99 of 183 ms against BaseX's 34 ms.

When a query uses a full-text search only through its first few hits
that pass some filters, `(ft:search(...)[P])[position() le N]`, the
engine reads first only the documents of the best few hits, `max(4N,
64)` of them. If fewer than `N` of those pass, the query runs again with
every hit. The answer is always the one reading every hit gives; only
the time differs. Which queries count, and why the answer cannot
change, is in `docs/query/evaluation.md` ("Best hits first").

Why: the engine reads every document a query needs before the query
runs (the evaluator never waits for storage), so it cannot read more
hits once the filter turns out to want them. A phrase of common words,
such as "u a" with 1,208 hits, spent most of its time reading every
hit's document and running the filter on all of them, where BaseX,
which reaches stored nodes directly, looks at about 20. With this the
lookup for "u a" went from about 134 ms to 34 ms, and the comparison's
phrase p99 (200 lookups) from about 160 ms to 33 ms, level with BaseX.

Chosen over only trimming the cost of reading each hit (no second runs,
less engine logic, but the slowest phrases stay near 140 ms). The cost:
a query whose filters reject most of the best hits does the first read
in vain and then reads everything, about the work of today plus the
small first read; and the engine has one more path to keep correct,
covered by tests that compare it with searching the nodes directly.
