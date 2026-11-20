# How Urdr is measured

Three questions decide whether Urdr is good enough: **is it small enough
on disk, is it fast enough, and is it correct?** Each has a target and a
job that measures it automatically. Numbers below are snapshots with their
date and commit; the daily guide refresh updates them.

## Disk size

**Measure:** size of the database on disk ÷ size of the XML loaded into
it, after compaction, with all indexes. The XML is the
[dictionary benchmark corpus](../testing/benchmarks.md#dictionary-and-tei-corpora),
generated to match a real Czech dictionary.

**Target: 3×** (Martin's decision). Indexes are what make a database
bigger than its files: they are extra copies of your data, sorted for fast
lookup. 3× buys automatic indexing of every path and value plus a
full-text index.

Where the space goes, per part, as a multiple of the XML size (10 MB
dictionary, after the changes recorded in the decisions linked):

| Part | Before | Now | Decision |
| --- | --- | --- | --- |
| Path index | 1.01× | 0.13× | `path-index-lists` |
| Full-text index | 1.07× | 0.35× | `fulltext-shared-records` |
| Whole data file | | about 3.3× | `fulltext-shared-records` |

The last nightly run at 100 MB (night of 20 Nov 2026, commit `230cbad`) measured
9.2×, but it predates compaction and the list layouts above; the next
nightly run on `main` will show the current figure.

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
| Fetch one entry as JSON or XML | under 10 ms |
| Lookup on a path never declared as an index | under 50 ms (p95) |
| Same lookups, cold cache | under 100 ms |
| Server memory with 1 GB loaded | under 2 GB |

Also: on the real najdislovo.cz queries, Urdr's median and p95 must be no
worse than the current MySQL site's.

Last nightly (100 MB, night of 20 Nov 2026, commit `230cbad`, shared CI runner):

| Lookup | p99 | Target |
| --- | --- | --- |
| Exact lemma | 0.81 ms | 5 ms |
| Lemma prefix, first 50 | 33.8 ms | 20 ms (not met yet) |
| Undeclared path | 0.84 ms | 50 ms |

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
for optional features Urdr does not claim (schema awareness, static
typing) count as "n/a" and are left out.

A **holdout** of 10% of the tests is kept apart. Fixes are made against
the other 90%; if the holdout's rate keeps pace, the fixes are real
improvements and not tuned to particular tests.

**Phase 1 target: 80%** for both XQuery 3.1 and XPath 3.1.

| Suite | 19 Nov 2026 baseline | 20 Nov 2026 (`0519b9a`) | Holdout |
| --- | --- | --- | --- |
| XQuery 3.1 | 7.4% | 62.4% (16,996 of 27,226) | 62.9% |
| XPath 3.1 | 6.0% | 72.9% (14,392 of 19,738) | 72.9% |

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
  network interface. Urdr runs the path lookup and the fetch of one entry
  so far; the accent-insensitive and full-text lookups follow with the
  fold collation and FT-03
  ([`docs/testing/comparison.md`](../testing/comparison.md)).
