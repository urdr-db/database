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

The last nightly run, 100 MB of dictionary XML (night of 30 Nov 2026,
commit `4ea8c0a`), measured **3.24×** after compaction (323.7 MB for
100.0 MB of XML), the same as on 29 Nov (commit `381a044`), 28 Nov
(commit `ddeccc6`), 27 Nov (commit `56c25e4`) and 26 Nov (commit
`7a1f8f3`) to the byte, in every part. It was 3.23× on 25 Nov (commit `1aca5c2`) and 3.13× on 24 Nov
(commit `58b5dd7`). The 0.01× from 25 to 26 Nov is the full-text index,
about 1 MB larger. The step from 24 to 25 Nov was the expected price of
two changes: documents are now stored in chunks of about 4 KiB instead
of 16 KiB, which makes lookups that read part of a document 10 to 40%
faster for about 3% more disk (decision `chunk-size`), and the full-text
index keeps pairs of common words as one entry (decision
`fulltext-common-pairs`). Before compaction the 100 MB database was
3.81× on 26 to 30 Nov, 3.41× on 25 Nov and 6.0× on 24 Nov; compaction
takes it back to the same size either way. Since 25 Nov the benchmark
loads the way `urdr import` does, building the indexes once at the end
([bulk imports](indexes.md#bulk-imports-building-the-value-index-at-the-end)),
which leaves far fewer old versions behind.

The weekly 1 GB run of 29 Nov 2026 (commit `381a044`) measured
**3.02×** (3,016 MB for 1,000 MB of XML), just over the 3× target. The
first 1 GB run, on 22 Nov (commit `1fb86af`), measured 2.90× and
predates the smaller chunks: almost all of the difference is the
documents part, 0.57× then and 0.65× now, as at 100 MB. Before
compaction the 1 GB database was 3.24×.

Where the space goes, per part, as a multiple of the XML size:

| Part | 100 MB, 30 Nov 2026 (`4ea8c0a`) | 100 MB, 29 Nov 2026 (`381a044`) | 1 GB, 29 Nov 2026 (`381a044`) | 1 GB, 22 Nov 2026 (`1fb86af`) | Decision |
| --- | --- | --- | --- | --- | --- |
| Documents | 0.65× | 0.65× | 0.65× | 0.57× | `chunk-size` |
| Path index | 0.13× | 0.13× | 0.13× | 0.13× | `path-index-lists` |
| Value index | 1.19× | 1.19× | 1.20× | 1.20× | |
| Range index | 0.61× | 0.61× | 0.61× | 0.61× | |
| Full-text index | 0.33× | 0.33× | 0.33× | 0.31× | `fulltext-shared-records`, `fulltext-unit-lengths`, `fulltext-common-pairs` |
| Page slack and old versions | 0.15× | 0.15× | 0.08× | 0.07× | |
| Log file | 0.17× | 0.17× | 0.02× | 0.02× | |
| Catalog | under 0.01× | under 0.01× | under 0.01× | under 0.01× | |
| **Whole database** | **3.24×** | **3.24×** | **3.02×** | **2.90×** | |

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

Last nightly (100 MB, night of 30 Nov 2026, commit `4ea8c0a`, shared CI
runner with 2 cores of an AMD EPYC 7763 and 7.9 GB of memory, 1,000
samples each), with the night before (commit `381a044`, on an AMD EPYC
9V74 runner with 2 cores and 7.9 GB), the weekly 1 GB run of that
commit (on an AMD EPYC 7763 runner with 2 cores and 7.9 GB) and the
first 1 GB run:

| Lookup | p99, 100 MB, 30 Nov (`4ea8c0a`) | p99, 100 MB, 29 Nov (`381a044`) | p99, 1 GB, 29 Nov (`381a044`) | p99, 1 GB, 22 Nov (`1fb86af`) | Target |
| --- | --- | --- | --- | --- | --- |
| Exact lemma | 0.06 ms | 0.05 ms | 0.07 ms | 0.14 ms | 5 ms |
| Lemma prefix, first 50 | 3.1 ms | 2.1 ms | 3.4 ms | 3.8 ms | 20 ms |
| Undeclared path | 0.06 ms | 0.04 ms | 0.07 ms | 0.15 ms | 50 ms |
| Full-text phrase, top 20 with snippets | 2.4 ms | 1.9 ms | 13.8 ms | 17.6 ms | 50 ms |
| Full-text proximity (`NEAR/5`), top 20 with snippets | 4.6 ms | 4.1 ms | 28.5 ms | not measured yet | 50 ms |
| Full-text fuzzy word, top 20 with snippets | 23.5 ms | 18.9 ms | 34.0 ms | not measured yet | 100 ms |

Every lookup meets its target at both sizes, by a wide margin. At
100 MB every lookup took 14 to 46% longer on 30 Nov than the night
before, and the medians moved about as much (prefix 1.66 to 2.17 ms, fuzzy
7.2 to 9.6 ms). Nothing that merged in between changes the query or index code the
benchmark runs; the 30 Nov run was on an AMD EPYC 7763, the 29 Nov run
on a 9V74, so this is the runner's CPU, not Urdr. At 1 GB the phrase search is
faster than on 22 Nov (17.6 to 13.8 ms) and the exact and path lookups
take half the time (the 22 Nov runner's CPU was not recorded, so part of that may be the machine); proximity and fuzzy search are measured at 1 GB for
the first time.

The 30 Nov 100 MB run loaded the 100 MB in 16 s and its memory peaked at
491 MB, as on the nights before. Two numbers that had grown on 28 and
29 Nov are back where they were on 26 and 27 Nov:

- **Compaction** took 1.8 s, against 4.7 s on 29 Nov, 3.9 s on 28 Nov
  and 1.8 s on 26 and 27 Nov.
- **Storing one more 171 KB file** afterwards, with every index updated
  at once as when a user saves a document, took 57 ms at the median and
  83 ms at most (8 files), against 172 ms and 368 ms on 29 Nov,
  202 ms and 374 ms on 28 Nov, and 56 ms and 83 ms on 27 Nov.

The 28 and 29 Nov runs were on an AMD EPYC 9V74, the others on a 7763.
So the runner explains both: on the 9V74 lookups are faster but
compaction and storing a file are slower, and Urdr itself did not get
slower there. Since 25 Nov the benchmark defers the indexes
during the load and builds them once at the end, as `urdr import` does,
and since 26 Nov that build reads each document once for all its
indexes (decision `bulk-import`); that took the load from 85 s plus
26 s of compaction on 24 Nov to 16 s plus a few seconds.

The weekly 1 GB run of 29 Nov is the first since those changes, and it
shows them:

| | 1 GB, 29 Nov 2026 (`381a044`) | 1 GB, 22 Nov 2026 (`1fb86af`) | Target |
| --- | --- | --- | --- |
| Load, indexes included | 188 s (3.1 min) | 4,088 s (68 min) | under 3 min |
| Compaction | 132 s (2.2 min) | 7.4 min | |
| Peak memory | 1.23 GB | 2.5 GB | under 2 GB |
| Storing one more 171 KB file, median and most | 424 ms and 650 ms | not measured | |

The load is about 22 times faster and only 8 s over its target; the
peak memory is now under its target. The bulk import mode, the single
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
CI run 2181, 1 Dec 2026, commit `8bcec9e`, and CI run 2208, late on
22 Dec 2026, commit `4e768cb`) give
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
  ranked with the XML databases (decision `mysql-baseline`). Urdr runs
  every lookup except phrase search: full-text search from XQuery
  (`ft:search`) has landed, but the comparison does not use it for Urdr
  yet ([`docs/testing/comparison.md`](../testing/comparison.md)).
