# Stored document chunks of 4 KiB

Taken on 24 Nov 2026 (Martin), after the nightly benchmark of 24 Nov
showed slower dictionary lookups.

Stored documents are cut into chunks of about 4 KiB instead of 16 KiB.
A lookup that returns one node decompresses the chunk holding it and
reads its records from the start of the chunk up to that node, so a
smaller chunk means less work for every node an index finds. On the
100 MB dictionary benchmark, measured in one container with alternating
runs: prefix lookups went from 5.0 to 2.9 ms (p50), exact and path
lookups got 11–24% faster, phrase p99 went from 5.0 to 4.3 ms, and the
load took as long as before. Through the server, with the five lookup
kinds mixed, queries per second rose from about 400 to 560 for one user
and from about 690 to 1,070 for 8 and 50 users; at 50 users the p99 fell
from 157 to 104 ms. The price is about 3% more space on disk
(313 → 322 MB), since smaller blocks compress less well, and 0–5% slower
reads of whole documents, since each chunk has a fixed cost: 2.65 → 2.75
ms for 170 KB dictionary files, 50 → 52 ms for a 5 MB XMark document, no
measurable change for a 5 MB dictionary document.

8 KiB was the middle option (prefix lookups 28% faster, 1% more space).

The size is used only when a document is written. Databases stored with
16 KiB chunks read as before; their documents get 4 KiB chunks when they
are stored again. The on-disk format does not change.
