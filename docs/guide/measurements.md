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

The last nightly run, 100 MB of dictionary XML (night of 25 Nov 2026,
commit `1aca5c2`), measured **3.23×** after compaction (322.8 MB for
100.0 MB of XML), up from 3.13× the night before (commit `58b5dd7`).
That is the expected price of two changes: documents are now stored in
chunks of about 4 KiB instead of 16 KiB, which makes lookups that read
part of a document 10 to 40% faster for about 3% more disk (decision
`chunk-size`), and the full-text index keeps pairs of common words as
one entry (decision `fulltext-common-pairs`). The
first weekly 1 GB run (22 Nov 2026, commit `1fb86af`) measured **2.90×**
(2,903 MB for 1,000 MB of XML) and predates both. Before compaction the
100 MB database was 3.41× on 25 Nov (6.0× on 24 Nov): the benchmark now
loads the way `urdr import` does, building the indexes once at the end
([bulk imports](indexes.md#bulk-imports-building-the-value-index-at-the-end)),
which leaves far fewer old versions behind.

Where the space goes, per part, as a multiple of the XML size:

| Part | 100 MB, 25 Nov 2026 (`1aca5c2`) | 100 MB, 24 Nov 2026 (`58b5dd7`) | 1 GB, 22 Nov 2026 (`1fb86af`) | Decision |
| --- | --- | --- | --- | --- |
| Documents | 0.65× | 0.57× | 0.57× | `chunk-size` |
| Path index | 0.13× | 0.13× | 0.13× | `path-index-lists` |
| Value index | 1.19× | 1.19× | 1.20× | |
| Range index | 0.61× | 0.61× | 0.61× | |
| Full-text index | 0.32× | 0.31× | 0.31× | `fulltext-shared-records`, `fulltext-unit-lengths`, `fulltext-common-pairs` |
| Page slack and old versions | 0.16× | 0.14× | 0.07× | |
| Log file | 0.17× | 0.17× | 0.02× | |
| Catalog | under 0.01× | under 0.01× | under 0.01× | |
| **Whole database** | **3.23×** | **3.13×** | **2.90×** | |

The log file has a fixed size (about 17 MB), so it weighs less in a
bigger database, and the 1 GB run lands under the 3× target. The value index is the largest part. At 100 MB the whole database is
above the 3× target, by 0.23×. The next weekly 1 GB run will show
whether the larger documents part pushes that size over 3× too.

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

Last nightly (100 MB, night of 25 Nov 2026, commit `1aca5c2`, shared CI
runner with 2 cores of an AMD EPYC 9V74 and 7.9 GB of memory, 1,000
samples each), with the night before and the first 1 GB run:

| Lookup | p99, 100 MB, 25 Nov (`1aca5c2`) | p99, 100 MB, 24 Nov (`58b5dd7`) | p99, 1 GB, 22 Nov (`1fb86af`) | Target |
| --- | --- | --- | --- | --- |
| Exact lemma | 0.06 ms | 0.18 ms | 0.14 ms | 5 ms |
| Lemma prefix, first 50 | 2.8 ms | 6.4 ms | 3.8 ms | 20 ms |
| Undeclared path | 0.06 ms | 0.19 ms | 0.15 ms | 50 ms |
| Full-text phrase, top 20 with snippets | 2.3 ms | 4.6 ms | 17.6 ms | 50 ms |
| Full-text proximity (`NEAR/5`), top 20 with snippets | 3.8 ms | not measured yet | not measured yet | 50 ms |
| Full-text fuzzy word, top 20 with snippets | 20.8 ms | not measured yet | not measured yet | 100 ms |

All six meet their targets, each by a wide margin. The 25 Nov lookups
are two to three times faster than the night before. Changes merged in
between aim at exactly this: smaller document chunks (decision
`chunk-size`), path matches kept between queries, and compiled query
plans reused. But the 24 Nov report did not yet record which machine it
ran on, so part of the gain may be a faster shared CI runner; from now
on the reports name the machine, and the next nights will tell. Proximity and fuzzy search are measured since 25 Nov.

The 25 Nov run loaded the 100 MB in 25 s plus 4.5 s of compaction,
against 85 s plus 26 s the night before: the benchmark now defers the
indexes during the load and builds them once at the end, as `urdr
import` does. The server used 426 MB of memory at the end of the run
and 434 MB at its peak (1,027 MB on 24 Nov). Storing one more 171 KB
file afterwards, with every index updated at once as when a user saves
a document, took 216 ms at the median and 397 ms at most (8 files).

The 1 GB run took 68 minutes to load (4,088 s) plus 7.4 minutes to
compact, against a target of 3 minutes, and peaked at 2.5 GB of memory
against a target of 2 GB. Both are still far off. Faster bulk imports
(the [bulk import mode](indexes.md#bulk-imports-building-the-value-index-at-the-end)
and multi-threaded index builds) and a smaller memory footprint during
compaction (at most 128 MiB for the copy's page cache; see
[Compaction](compaction.md)) are the work aimed at them; the 1 GB run
predates the compaction changes.

**How it runs:** `urdr-dictbench` every night at 100 MB and every Sunday
at 1 GB, plus parse benchmarks on XMark data. Shared CI runners are
noisy, so changes under about 5% are treated as noise. Once a row meets
its target, a regression of more than 5% blocks merging.

Full list: [`docs/benchmarks.md`](../benchmarks.md); how to run them:
[`docs/testing/benchmarks.md`](../testing/benchmarks.md).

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

| Suite | 21 Nov 2026 (`4a4cd5f`) | 22 Nov 2026 (`1fb86af`) | 23 Nov 2026 (`9dc863b`) | 24 Nov 2026 (`58b5dd7`) | Holdout, 24 Nov 2026 |
| --- | --- | --- | --- | --- | --- |
| XQuery 3.1 | 94.7% (25,770 of 27,226) | 99.9% (27,559 of 27,596) | 99.7% (28,251 of 28,338) | 99.98% (28,437 of 28,444) | 100% (3,176 of 3,176) |
| XPath 3.1 | 95.7% (18,890 of 19,738) | 99.96% (19,976 of 19,984) | 99.9% (20,057 of 20,076) | 99.99% (20,178 of 20,180) | 100% (2,272 of 2,272) |

On 25 Nov 2026 (CI run 1363, commit `1aca5c2`): XQuery 3.1 **99.98%**
(28,444 of 28,451), XPath 3.1 **99.99%** (20,185 of 20,187), and the
holdout 100% in both (3,177 of 3,177 and 2,273 of 2,273). Seven more
XQuery and seven more XPath tests apply than the day before, after
`fn:format-dateTime` learned every IANA time zone name, and they all
pass; 7 XQuery and 2 XPath tests still fail, as the day before.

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
  loaded into all three every Saturday, and load time, size on disk and
  lookup latency are compared, with the same indexes and over each server's
  network interface. MySQL 8.4 runs beside them as a relational reference
  for the exact, prefix and fetch lookups: it cannot query XML, so it shows
  how fast a table database handles the same amount of data and is not
  ranked with the XML databases (decision `mysql-baseline`). Urdr runs
  every lookup except phrase search: full-text search from XQuery
  (`ft:search`) has landed, but the comparison does not use it for Urdr
  yet ([`docs/testing/comparison.md`](../testing/comparison.md)).
