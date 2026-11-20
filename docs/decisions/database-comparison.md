# How Urdr is compared with eXist-db and BaseX for speed and size

Taken on 20 Nov 2026 by the maintainer, for work package P1-33.

Urdr's load time, size on disk and lookup latency are compared with
eXist-db and BaseX on the same generated dictionary, on the same machine,
in the same run:

- **Matching indexes.** Each reference gets the indexes an expert would
  give it for the workload: in eXist-db, a Lucene full-text index and range
  indexes on the looked-up paths (`collection.xconf`); in BaseX, the text,
  attribute and full-text indexes with diacritics folded. Chosen over
  out-of-the-box defaults, where eXist-db without a range index scans every
  document and Urdr, which indexes every path by itself, would look better
  than it is. Running both set-ups would double the run time for little.
- **Weekly at 100 MB, and on demand.** A scheduled run once a week and a
  manual run from the Actions tab. Chosen over nightly, which costs about
  seven times the Actions minutes while the references do not change
  between nights (Urdr's own nightly charts already catch regressions), and
  over hand-runs only, which leave the charts without points. 1 GB is left
  out: loading it into eXist-db on a shared runner can take hours.
- **Over each server's network interface.** One client times every query
  against Urdr's server, BaseX's server and eXist-db's REST API, from the
  moment a request is sent until the last byte of the answer arrives. Each
  server's own query time is recorded beside it where the server reports
  one, so a difference that comes only from the protocol can be told
  apart. Chosen over timing inside each process, which measures pure
  engine speed but cannot treat eXist-db the same way as the others.

Each query is written once per database, and the run checks that the
three return the same number of results, so no database is timed doing
less work than the others.

The comparison starts before Urdr can answer every lookup over the
network: a query reads one named document until `fn:collection` exists
(decision 32), and full-text search from XQuery arrives with FT-03. Those
lookups are reported as not supported yet and their charts show BaseX and
eXist-db alone until then. Chosen over waiting for those features (nothing
compared meanwhile, not even size) and over timing Urdr's missing lookups
inside the process (not measured the same way as the rest).
