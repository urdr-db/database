# Unit lengths in full-text postings

Taken on 21 Nov 2026 by the maintainer, after phrase lookups with two
common words missed the 1 GB target (50 ms) by six times.

BM25 ranks a unit partly by its length: a short entry that matches
beats a long one. The index kept each unit's number of words only in
`ft.units`, one list per document. A search ranked every matching unit,
so it walked those lists for every document with a hit. For the phrase
"a i" in the 1 GB dictionary, 45,700 units match across all 5,800
documents, and that walk took about 240 of the lookup's 300 ms.

Every posting piece now carries its unit's number of words, in
`ft.post` and `ft.shared` alike (layout version 3). A search ranks its
hits from the postings alone and reads `ft.units` only for the labels
of the hits it returns. The engine asks for just the hits a query can
use (`FullTextIndex::search_best`). The full-text index grows by one
varint per piece. The dictionary at 100 MB stays at 2.71× the XML. An
index of an earlier layout is rebuilt when its database opens, as for
any version change; the 1 GB dictionary took 73 s on a 4-core machine.

Phrase lookups at 1 GB, p99: 105 → 52 ms; "a i" 300 → 100 ms. At
100 MB, 25 → 15 ms.

Chosen over keeping unit lengths in memory, per database, until the
next write. That needed no change to the format, but the first search
after a start or a write would still pay the whole walk. It would take
about 50 MB of memory per GB of text, and it would be fast only once
warm.
