# Test coverage

**Coverage** is the share of the code that runs while the tests run. A
line that never runs in any test is a blind spot: a bug there is not
caught. A line that runs is not proven correct, so coverage is used to
find untested code, never as a score to push up (decision
`coverage-tracking`).

## Nightly report

The `Test coverage` job in `nightly.yml` runs by hand from the Actions tab
(its nightly schedule was stopped on 30 Nov 2026):

1. `cargo llvm-cov nextest --workspace` with all test data fetched
   (`scripts/fetch-testdata.sh`), so the XSD, XML, RELAX NG, Schematron,
   XQUTS and other suite tests count. Documentation examples are left out.
2. The TypeScript client's unit and live tests with Node's built-in
   coverage, against a debug build of the server. Its generated protobuf
   code is left out.
3. `scripts/coverage-summary.py` writes `summary.json` and a table per
   crate, least covered first, to the run summary.

The `coverage` artifact (7 days) holds the HTML report, where every
source line is marked as run or not, the JSON summaries and the
TypeScript client's `lcov` file.

The job only measures. It fails only when a test fails or the build
breaks; a low or falling number never fails it.

## Charts

`scripts/chartbook.sh coverage` sends two charts to the chart notebook
when the `CHARTBOOK_TOKEN` secret is set. Only runs on `main` send; a run on a
branch does not add to the trend:

| Chart | Lines |
| --- | --- |
| `coverage-lines` | Rust workspace and TypeScript client, percent of lines |
| `coverage-crate-lines` | One line per crate, percent of lines |

## Measuring locally

```sh
cargo install cargo-llvm-cov --locked
rustup component add llvm-tools-preview
cargo llvm-cov --workspace --html          # target/llvm-cov/html/index.html
```

Without `scripts/fetch-testdata.sh` the suite tests skip, so the numbers
for `urdr-xml-validate`, `urdr-xml-parse` and the query crates come out
lower than the nightly ones. The QT3 and XSLT 3.0 suites run as separate
reports, not as tests, so they are not part of either number.

Studio is not measured nightly. Its browser tests can be measured by
switching on Chromium's code coverage per page; that needs a change to its
test fixtures and is left for a Studio pull request.

## Measured

24 Nov 2026, `main` at 5b0da8b, by hand without the suite test data: Rust
82.1% of lines, TypeScript client 90.4% (without generated code), Studio
about 81%. Details in the maintainer's report of that day.
