# How Urdr is measured

Three questions decide whether Urdr is good enough: **is it small enough
on disk, is it fast enough, and is it correct?** Each has a target and a
job that measures it automatically. Numbers below are snapshots with their
date and commit; the daily guide refresh updates them.

## Disk size

**Measure:** size of the database on disk ÷ size of the XML loaded into
it, after compaction, with all indexes. The XML is the
[dictionary benchmark corpus](../testing/benchmarks.md#dictionary-and-tei-corpora),
a generated, synthetic dictionary.

**Target: 3×** (Martin's decision). Indexes are what make a database
bigger than its files: they are extra copies of your data, sorted for fast
lookup. 3× buys automatic indexing of every path and value plus a
full-text index.

The last run, 100 MB of dictionary XML (1 Jan 2027, commit `c2be730`),
measured **3.24×** after compaction (323.7 MB for 100.0 MB of XML), the
same as every run since 26 Nov (commit `7a1f8f3`), in every part. It was 3.23× on 25 Nov (commit `1aca5c2`) and 3.13× on 24 Nov
(commit `58b5dd7`). The 0.01× from 25 to 26 Nov is the full-text index,
about 1 MB larger. The step from 24 to 25 Nov was the expected price of
two changes: documents are now stored in chunks of about 4 KiB instead
of 16 KiB, which makes lookups that read part of a document 10 to 40%
faster for about 3% more disk (decision `chunk-size`), and the full-text
index keeps pairs of common words as one entry (decision
`fulltext-common-pairs`). Before compaction the 100 MB database was
3.63× on 25, 29 and 30 Dec and 1 Jan, 3.81× on 23 Dec and on 26 to 30 Nov, 3.41× on 25 Nov and 6.0× on 24 Nov; compaction
takes it back to the same size either way. Since 25 Nov the benchmark
loads the way `urdr import` does, building the indexes once at the end
([bulk imports](indexes.md#bulk-imports-building-the-value-index-at-the-end)),
which leaves far fewer old versions behind.

The last 1 GB run (30 Dec 2026, commit `9d30892`) measured **3.02×**
(3,016 MB for 1,000 MB of XML), just over the 3× target and the same as
on 29 Dec (commit `46cefad`), 25 Dec (commit `d6f82ea`) and 29 Nov (commit `381a044`). The changes
that made small edits fast, listed [below](#small-edits-to-a-large-document),
take no more space. The first 1 GB run, on 22 Nov (commit
`1fb86af`), measured 2.90× and predates the smaller chunks: almost all of
the difference is the documents part, 0.57× then and 0.65× now, as at
100 MB. Before compaction the 1 GB database was 3.24×.

Where the space goes, per part, as a multiple of the XML size:

| Part | 100 MB, 1 Jan 2027 (`c2be730`) | 100 MB, 30 Dec 2026 (`9d30892`) | 1 GB, 30 Dec 2026 (`9d30892`) | 1 GB, 29 Dec 2026 (`46cefad`) | Decision |
| --- | --- | --- | --- | --- | --- |
| Documents | 0.65× | 0.65× | 0.65× | 0.65× | `chunk-size` |
| Path index | 0.13× | 0.13× | 0.13× | 0.13× | `path-index-lists` |
| Value index | 1.19× | 1.19× | 1.20× | 1.20× | |
| Range index | 0.61× | 0.61× | 0.61× | 0.61× | |
| Full-text index | 0.33× | 0.33× | 0.33× | 0.33× | `fulltext-shared-records`, `fulltext-unit-lengths`, `fulltext-common-pairs` |
| Page slack and old versions | 0.15× | 0.15× | 0.08× | 0.08× | |
| Log file | 0.17× | 0.17× | 0.02× | 0.02× | |
| Catalog | under 0.01× | under 0.01× | under 0.01× | under 0.01× | |
| **Whole database** | **3.24×** | **3.24×** | **3.02×** | **3.02×** | |

The log file has a fixed size (about 17 MB), so it weighs less in a
bigger database. The value index is the largest part. Both sizes are
now above the 3× target: 100 MB by 0.24×, 1 GB by 0.02×.

**Where to see it:** chart `dict-size-ratio` and `dict-size-parts` in the
maintainer's chart notebook, and the JSON on the `bench-results` branch.

## Speed

The dictionary and TEI workloads, on a reference machine (8 cores, NVMe
SSD, 16 GB RAM), p99 with a warm cache. **p99** means 99 of 100 lookups
are at least this fast; it shows the slow tail that a plain average
hides.

| Operation | Target |
| --- | --- |
| Bulk load 1 GB dictionary, indexes included | under 3 min |
| Exact lemma lookup, accent- and case-insensitive | under 5 ms |
| Lemma prefix search, top 50, Czech order | under 20 ms |
| Full-text phrase, top 20 with snippets | under 50 ms |
| Full-text proximity (`NEAR/5`), top 20 with snippets | under 50 ms |
| Full-text fuzzy word (`word~`), top 20 with snippets | under 100 ms |
| Fetch one entry as JSON or XML | under 10 ms |
| Lookup on a path never declared as an index | under 50 ms (p95) |
| Same lookups, cold cache | under 100 ms |
| Server memory with 1 GB loaded | under 2 GB |

Also: on the real najdislovo.cz queries, Urdr's median and p95 must be no
worse than the current MySQL site's.

The last run at 100 MB is of 1 Jan 2027 (commit `c2be730`) and the last
at 1 GB of 30 Dec 2026 (commit `9d30892`), on shared CI runners with
4 cores and 16 GB of memory, 1,000 samples each. The table compares them
with earlier runs. The processors differ, and that matters when you
compare columns. The three runs at 100 MB each had another one: an AMD
EPYC 9V74 on 1 Jan, an Intel Xeon 6975P-C on 30 Dec and an AMD EPYC 7763
on 29 Dec. Both runs at 1 GB had the same model, an Intel Xeon 8370C.

| Lookup | p99, 100 MB, 1 Jan (`c2be730`) | p99, 100 MB, 30 Dec (`9d30892`) | p99, 100 MB, 29 Dec (`46cefad`) | p99, 1 GB, 30 Dec (`9d30892`) | p99, 1 GB, 29 Dec (`46cefad`) | Target |
| --- | --- | --- | --- | --- | --- | --- |
| Exact lemma | 0.05 ms | 0.04 ms | 0.06 ms | 0.06 ms | 0.06 ms | 5 ms |
| Lemma prefix, first 50 | 1.8 ms | 1.7 ms | 2.3 ms | 2.5 ms | 2.3 ms | 20 ms |
| Undeclared path | 0.04 ms | 0.05 ms | 0.06 ms | 0.06 ms | 0.06 ms | 50 ms |
| Full-text phrase, top 20 with snippets | 1.7 ms | 1.6 ms | 2.8 ms | 10.8 ms | 13.4 ms | 50 ms |
| Full-text proximity (`NEAR/5`), top 20 with snippets | 3.3 ms | 3.0 ms | 4.5 ms | 27.0 ms | 29.6 ms | 50 ms |
| Full-text fuzzy word, top 20 with snippets | 17.0 ms | 12.9 ms | 21.8 ms | 27.9 ms | 26.9 ms | 100 ms |

Every lookup meets its target at both sizes, by a wide margin. At 100 MB
the differences are mostly those between the processors: no engine code
changed between the runs of 30 Dec and 1 Jan, so what moved there is the
machine and not Urdr. At 1 GB, on the same processor model on both days,
the slowest phrase searches took 19% less time on 30 Dec than on 29 Dec
and the slowest proximity searches 9% less, and the other lookups 4 to
10% more. One run on a shared runner cannot tell small differences from
noise.

The faster phrase and proximity searches fit a change in Urdr 0.7.1. The
full-text index holds a list of places for every word, and a search reads
through these lists. 0.7.0 had made reading them slower; 0.7.1 reads them
faster than before 0.7.0 (decision `unit-numbers`). Measured by hand when
the change was made (30 Dec 2026, commit `1674b13`), at 100 MB, as the
median of 6 runs of each version in turns on one machine with 4 cores:

| p99 | 23 Dec (`e86bd2c`) | 29 Dec (`46cefad`) | With the change |
| --- | --- | --- | --- |
| Full-text phrase | 2.46 ms | 2.64 ms | 2.13 ms |
| Full-text proximity (`NEAR/5`) | 4.63 ms | 4.67 ms | 4.10 ms |

The 1 Jan run loaded the 100 MB in 10 s (7 s on 30 Dec, 10 s on 29 Dec)
and compacted the database in 2.9 s (1.0 s on 30 Dec). Its memory peaked
at 511 MB. **Storing one more 171 KB file** afterwards, with every index
updated at once as when a user saves a document, took 114 ms at the median
and 233 ms at most (8 files), against 41 ms and 72 ms on 30 Dec and 54 ms
and 76 ms on 29 Dec. The engine code is the same as on 30 Dec: storing
also waits for the disk, which differs from runner to runner. The load
builds its indexes on as many threads as the machine runs at once, so
more cores help there.

On 28 and 29 Nov compaction took 3.9 and 4.7 s and storing a file 202
and 172 ms at the median. Those runs were on an AMD EPYC 9V74, the other November
runs on a 7763, so that was the runner and not Urdr. Since 25 Nov the benchmark defers the indexes
during the load and builds them once at the end, as `urdr import` does,
and since 26 Nov that build reads each document once for all its
indexes (decision `bulk-import`); that took the load from 85 s plus
26 s of compaction on 24 Nov to 16 s plus a few seconds.

At 1 GB:

| | 1 GB, 30 Dec 2026 (`9d30892`) | 1 GB, 29 Dec 2026 (`46cefad`) | 1 GB, 25 Dec 2026 (`d6f82ea`) | 1 GB, 29 Nov 2026 (`381a044`) | 1 GB, 22 Nov 2026 (`1fb86af`) | Target |
| --- | --- | --- | --- | --- | --- | --- |
| Load, indexes included | 136 s (2.3 min) | 123 s (2.1 min) | 175 s (2.9 min) | 188 s (3.1 min) | 4,088 s (68 min) | under 3 min |
| Compaction | 68 s (1.1 min) | 82 s (1.4 min) | 86 s (1.4 min) | 132 s (2.2 min) | 7.4 min | |
| Peak memory | 1.26 GB | 1.26 GB | 1.26 GB | 1.23 GB | 2.5 GB | under 2 GB |
| Storing one more 171 KB file, median and most | 257 ms and 351 ms | 268 ms and 374 ms | 368 ms and 463 ms | 424 ms and 650 ms | not measured | |

The load is about 30 times faster than on 22 Nov and under its target for
the third run in a row. It took 11% longer than on 29 Dec, and compaction
17% less, on the same processor model; nothing that merged in between
changes how either works, so that shows how much two runs can differ. The
run of 25 Dec was on another processor, an AMD EPYC 9V74, and that of
29 Nov had only 2 cores and 7.9 GB of memory. The peak memory is under
its target as well.
The bulk import mode, the single
reading of each document for all its indexes and compaction's smaller
page cache (at most 128 MiB for the copy; see [Compaction](compaction.md))
are the work behind it.

**How it runs:** `urdr-dictbench`, started by hand at 100 MB or 1 GB
(until 30 Nov 2026 it ran every night at 100 MB and every Sunday at
1 GB), plus parse benchmarks on XMark data. Shared CI runners are
noisy, so changes under about 5% are treated as noise. Once a row meets
its target, a regression of more than 5% blocks merging.

Full list: [`docs/benchmarks.md`](../benchmarks.md); how to run them:
[`docs/testing/benchmarks.md`](../testing/benchmarks.md).

### Small edits to a large document

Since 29 Dec 2026 an [update query](updates.md#update-queries) that finds
its place through an index reads and writes only that place, instead of
storing the whole document again. These numbers were measured by hand when
the change was made: one update query on a 20 MB document with 133,000
entries, on a machine with 4 cores. They have no target.

| Edit | Before | After |
| --- | --- | --- |
| One attribute, text, entry or element name | 5.5 to 6.7 s | 5 to 21 ms |
| Some words of one entry, with a full-text index | 9.4 to 9.7 s | 3 ms |
| One entry added or deleted, with a full-text index | 9.6 to 9.7 s | 4 to 5 ms |
| A value in every 100th entry | 5.7 to 6.2 s | 2.3 s |
| A value in every entry | 47 s | 3.6 to 4.6 s |

The last two rows change too many places to read them one by one, so the
document is still read whole there. What got faster is the writing and,
in the last row, checking that no place is changed twice (decisions
`partial-writes`, `edit-reads` and `unit-numbers`). The steps are in
[`docs/benchmarks.md`](../benchmarks.md).

### Backups, compaction and saving beside other work

Since 23 Dec 2026 a backup, a compaction and a checkpoint (writing changed
pages from memory into the database file) no longer make everybody else
wait. These numbers were measured by hand when the changes were made, on
the 1 GB dictionary and a machine with 4 cores. They have no target.

| | Before | After | Decision |
| --- | --- | --- | --- |
| Longest wait of a request during a backup | 56 s | 35 ms | `copy-in-pieces` |
| The backup, with nothing else going on | 56 s | 24 s | `copy-in-pieces` |
| Longest wait of a request during a compaction, right after saving 260 documents of 171 KB | 52 s | 0.65 s | `online-compaction` |
| That compaction | 70 s | 47 s | `online-compaction` |
| Three clients saving 171 KB documents without a break: saves per second | 5.2 | 6.9 | `checkpoints-beside-jobs` |
| Longest wait of a small request beside them | 1.2 s | 0.6 s | `checkpoints-beside-jobs` |

### Opening a connection

Before the first request, client and server agree on a key for the
encryption ([Encrypted connections](security.md#encrypted-connections)).
Since 25 Dec 2026 that withstands quantum computers and still takes less
computing than before. Measured by hand when the change was made, with
client and server on one machine and no network between them (decision
`tls-library`). There is no target.

| | Before | After |
| --- | --- | --- |
| Computing on both sides, to open one connection | 1.8 ms | 0.8 ms |

Each side also sends about 1 KB more while the connection opens. An
application that keeps its connection open pays this once.

### Queries over a whole collection

Some queries no index can answer, so they read every document. Since
22 Dec 2026 Urdr reads a collection one document at a time for them, and
puts documents back when a query holds too many
([Searching collections](collections.md#which-lookups-stay-fast)). These
numbers were measured by hand on generated dictionary XML when the two
changes were made (commits `dcad8e9` and `083a5e2`), on a machine with
4 cores. They are not part of `urdr-dictbench` and have no target.
Memory is the server's peak.

| Query | Before | After |
| --- | --- | --- |
| 1 GB, a loop over the documents | 8.5 GB, 33 s | 1.2 GB, 15 s |
| 1 GB, a path over the collection | 9.3 GB, 36 s | 1.4 GB, 38 s |
| 1 GB, sorting its 5,827 documents, limit 2 GiB (default) | 8.5 GB, 23 s | 3.3 GB, 29 s |
| 1 GB, sorting its 5,827 documents, limit 512 MiB | not measured | 1.4 GB, 29 s |
| 100 MB, eight loops at once | 6.2 GB, 6.1 s | 0.6 GB, 3.5 s |
| 100 MB, five scans in one loop | 3.8 s | 5.4 s |

The last row and the sorts got slower, because they read documents twice:
that is the price for the lower memory. "Limit" is `query_memory`
([Memory](configuration.md#memory)).

### Transforming a document as a stream

A streamed XSLT transformation reads its document piece by piece instead
of holding all of it in memory ([Transforming with XSLT](xslt.md)). Since
26 Dec 2026 Urdr reads XML from a stream with its own code instead of a
library's. Measured by hand when the change was made, on the 100 MB XMark
document (commit `2b293e8`, decision `own-xml-tokenizer`). There is no
target. It helps with XML sent along with the request, not with documents
stored in Urdr, which are read from the database without parsing them again.

| | Before | After |
| --- | --- | --- |
| Reading the document from a stream | 838 ms | 545 ms |
| A streamed transformation that copies it | 2.21 s | 1.50 s |

## Correctness: W3C QT3 pass rate

**QT3** is the W3C's official test suite for XPath and XQuery, about
30,000 small queries, each with its expected answer. The pass rate is the
share of the tests that apply to Urdr that it answers correctly. Tests
for optional features Urdr does not offer yet count as "n/a" and are
left out. Since 21 Nov 2026, tests
written for older language versions (XQuery 1.0 and 3.0, XPath 2.0 and
3.0) run in that version and count as applicable, and static-typing
tests run with static typing on, so more tests apply than before.

A **holdout** of 10% of the tests is kept apart. Fixes are made against
the other 90%; if the holdout's rate keeps pace, the fixes are real
improvements and not tuned to particular tests.

**Phase 1 target: 80%** for both XQuery 3.1 and XPath 3.1.

| Suite | 21 Nov 2026 (`4a4cd5f`) | 22 Nov 2026 (`1fb86af`) | 23 Nov 2026 (`9dc863b`) | 24 Nov 2026 (`58b5dd7`) | 25 Nov 2026 (`1aca5c2`) | Holdout, 25 Nov 2026 |
| --- | --- | --- | --- | --- | --- | --- |
| XQuery 3.1 | 94.7% (25,770 of 27,226) | 99.9% (27,559 of 27,596) | 99.7% (28,251 of 28,338) | 99.98% (28,437 of 28,444) | 99.98% (28,444 of 28,451) | 100% (3,177 of 3,177) |
| XPath 3.1 | 95.7% (18,890 of 19,738) | 99.96% (19,976 of 19,984) | 99.9% (20,057 of 20,076) | 99.99% (20,178 of 20,180) | 99.99% (20,185 of 20,187) | 100% (2,273 of 2,273) |

On 26 Nov 2026 (the `QT3 report` job of CI run 1668, commit
`24ff14c`): XQuery 3.1 **99.996%** (28,453 of 28,454) and XPath 3.1
**100%** (20,189 of 20,189), with the holdout at 100% in both (3,177
of 3,177 and 2,273 of 2,273). The latest successful runs on `main`
(CI run 1862, late on 26 Nov 2026, commit `56c25e4`, CI run 1943,
28 Nov 2026, commit `da003b3`, CI run 2098, 29 Nov 2026, commit
`381a044`, CI run 2128, late on 29 Nov 2026, commit `4ea8c0a`, and
CI run 2179 of urdr-db/database, 30 Nov 2026, commit `17c238b`,
CI run 2181, 1 Dec 2026, commit `8bcec9e`, CI run 2208, late on
22 Dec 2026, commit `4e768cb`, CI run 2246, late on 23 Dec 2026,
commit `3fcc8e4`, CI run 2275, 25 Dec 2026, commit `1f36d84`,
CI run 2286, 28 Dec 2026, commit `875ec1c`, CI run 2290, late on
28 Dec 2026, commit `4d16558`, CI run 2327, late on 29 Dec 2026,
commit `a4361c2`, and CI run 2355, late on 30 Dec 2026, commit
`197545f`) give
exactly the same numbers, holdout included. Since
28 Nov the runner gives each test's query as many threads as a server
would by default (the machine's cores, up to four; see
`query_cores` in [Configuration](configuration.md)), and no result
changed. Of the 7 XQuery and 2 XPath tests that
failed on 25 Nov, only one XQuery test still fails. Three more XQuery
and two more XPath tests apply than the day before, and they pass.

The 19 Nov baseline was 7.4% for XQuery and 6.0% for XPath, and 20 Nov
was 62.4% and 72.9%. Both suites
are far past the 80% target, and the holdout keeps pace. The small dip
on 23 Nov is not a step back: the query engine now offers schema import,
schema validation and typed data to the test suite, so about 740 XQuery
and 90 XPath tests that were "n/a" now count, and most of them pass. The
23 Nov numbers are from the `QT3 report` job of CI run 824 on `main`.
On 24 Nov (CI run 1113, commit `58b5dd7`) only 7 applicable XQuery tests
and 2 XPath tests fail, and the holdout passes every applicable test in
both suites.

Since 24 Nov a pull request that makes a test fail that passes on
`main` fails its CI checks (decision `conformance-guard`).

**Where to see it:** the `QT3 report` job on every pull request and push
to `main` uploads an HTML report; the chart `qt3-pass-rate` tracks it.
Details: [`docs/testing/qt3.md`](../testing/qt3.md).

## Other checks

- **Crash safety:** the server is killed at random moments, and a
  simulated disk loses or reorders unsynced writes; every acknowledged
  commit must survive
  ([`docs/testing/crashtest.md`](../testing/crashtest.md),
  [`docs/testing/simulation.md`](../testing/simulation.md)).
- **Answer check:** the same queries run in Urdr, BaseX and eXist-db, and
  every difference is reported
  ([`docs/testing/difftest.md`](../testing/difftest.md)).
- **Speed and size next to BaseX and eXist-db:** the same dictionary is
  loaded into all three when the comparison is started by hand (until
  30 Nov 2026 every week), and load time, size on disk and
  lookup latency are compared, with the same indexes and over each server's
  network interface. MySQL 8.4 runs beside them as a relational reference
  for the exact, prefix and fetch lookups: it cannot query XML, so it shows
  how fast a table database handles the same amount of data and is not
  ranked with the XML databases (decision `mysql-baseline`).
  Details: [`docs/testing/comparison.md`](../testing/comparison.md).

The last comparison, 100 MB (30 Dec 2026, commit `9d30892`, shared CI
runner with 4 cores of an AMD EPYC 9V74 and 16 GB of memory, 200 samples
per lookup). All servers gave the same number of results for every lookup
they answer. Lookup times are p99, as the client saw them:

| | Urdr | BaseX | eXist-db | MySQL (relational reference) |
| --- | --- | --- | --- | --- |
| Bulk load | 10.9 s | 8.7 s | 42.6 s | 7.8 s |
| Size on disk ÷ XML size | 2.80× | 2.13× | 3.21× | 2.81× |
| Exact lemma | 0.31 ms | 11.5 ms | 36 ms | 0.14 ms |
| Lemma prefix, first 50 in Czech order | 2.7 ms | 232 ms | 960 ms | 23 ms |
| Path with an attribute value | 0.70 ms | 2.1 ms | 4.6 ms | not compared |
| Phrase, best 20 marked | 5.2 ms | 23 ms | 1,420 ms | not compared |
| One entry from a named document | 1.1 ms | 1.9 ms | 5.5 ms | 0.18 ms |

Compare the servers within this table, not with an older one: the run of
29 Dec (commit `46cefad`) had an older processor (an AMD EPYC 7763) and
that of 25 Dec (commit `d6f82ea`) a newer one (an AMD EPYC 9V45).
Loading is close between Urdr and BaseX: BaseX was faster on 25, 29 and
30 Dec (8.7 against 10.9 s this time) and a little slower on 23 Dec
(10.4 against 9.7 s).

Urdr is smaller here than under [Disk size](#disk-size) because this
database has no declared range indexes.
