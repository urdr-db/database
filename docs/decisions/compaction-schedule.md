# When compaction runs

Taken on 20 Nov 2026, for work package P1-10.

The server compacts a database (decision 77) on request, through
`urdr compact`, `\compact` in the shell or the `CompactDatabase` request,
which need `manage` on the database. It also compacts at the end of an
import that stored at least 16 MB of XML, when the user may; `urdr import
--compact` and `--no-compact` override that. The engine ran the copy on
the database's worker thread between jobs, so jobs queued meanwhile waited
and then ran on the compacted files; since decision `online-compaction`
they go on while the copy is made.

Chosen over compacting after every import (one small file added to a big
database would pause writes for minutes), only on request (files stay
about twice as big for those who forget), and the server deciding when
it is idle (pauses at moments nobody chose).
