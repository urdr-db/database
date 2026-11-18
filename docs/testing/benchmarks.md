# Benchmarks (`urdr-bench`)

`urdr-bench` holds the XMark document generator and the criterion benchmarks. It implements work package P0-06.

## XMark documents

`urdr_bench::xmark::generate(scale, seed, out)` writes an XMark-shaped auction document: items in six regions, categories, a category graph, people, open and closed auctions. Element counts per scale factor match the original `xmlgen`, and sizes are close to it (about 1.06 MB at 0.01, 10.4 MB at 0.1 and 104 MB at 1.0). The text and exact bytes differ from `xmlgen`, so results compare across Urdr versions, not with published XMark numbers. Output depends only on the scale factor and seed.

```sh
cargo run --release -p urdr-bench --bin urdr-xmark -- 0.1 xmark-0.1.xml
```

Benchmarks generate their documents on first use under `target/tmp/xmark/`.

## Running benchmarks

```sh
cargo bench -p urdr-bench                              # scale factors 0.01 and 0.1
URDR_BENCH_SCALES=0.01,0.1,1 cargo bench -p urdr-bench # also 1.0
```

| Benchmark | Measures |
| --- | --- |
| `parse/quick-xml/<scale>` | Parse-only baseline: the full `quick-xml` event stream with names, attributes and text decoded. A `urdr-xml-parse` group joins it when P0-12 lands. |

## Nightly archive

`.github/workflows/bench.yml` runs every night at 02:17 UTC (and on demand) on `main`. It benchmarks scale factors 0.01, 0.1 and 1, gathers the criterion estimates with `urdr-bench-collect` into one JSON file (commit, date, runner, and mean, median and standard deviation per benchmark), uploads it as an artifact, and commits it to the orphan `bench-results` branch as `results/<date>-<commit>.json`. That branch is the long-term record; only this job has write access, and only for that push.

Hosted runners are noisy, so treat changes under about 5% as noise.

## Live charts

After the archive step, the nightly job on `main` also sends each result to the maintainer's chart notebook through its live data API (`scripts/chartbook.sh bench`). The `bench-results` branch stays the record, and the charts are only a view of it. Two charts are fed, with one line per benchmark (for example "quick-xml, XMark 0.1") and the commit time on the x axis:

| Identifier | Value |
| --- | --- |
| `parse-throughput` | MB/s (10^6 bytes per second) over the mean time |
| `parse-time` | Mean time in ms, with whiskers at ± one standard deviation |

Nothing is sent without the `CHARTBOOK_TOKEN` repository secret. A send that fails only prints a warning and never fails the job. The script retries `429` and `503` responses, waiting as long as `Retry-After` asks (at most 60 s).

