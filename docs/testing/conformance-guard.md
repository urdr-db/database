# Conformance guard

The QT3 and XSLT 3.0 jobs in CI fail a pull request that breaks a test case
passing on `main` (decision `conformance-guard`). The pass rate itself is
still only measured and charted; the guard looks at individual cases.

## How it works

1. Every run of the QT3 or XSLT 3.0 job on `main` records the cases that
   passed (`scripts/conformance-guard.py record`) and uploads the list as
   the `qt3-passing` or `xslt30-passing` artifact, kept for 30 days. The
   list holds the suite commit and, for the holdout, only the pass count
   per spec.
2. On a pull request, the job downloads the list from the run on `main`
   for the pull request's base commit, or the newest one
   (`scripts/conformance-baseline.sh`), and compares
   (`scripts/conformance-guard.py compare`).
3. A case that passed on `main` and now fails or errors fails the job. The
   run summary lists each case with its new outcome and reason.

The job needs `actions: read` to download another run's artifact; both
jobs in `ci.yml` and `extras.yml` have it.

## What only warns

- No list from `main` within 30 days (artifacts expired): nothing is
  compared.
- The suite commit (`qt3-commit.txt`, `xslt30-commit.txt`) differs from the
  list's: test names may have changed, so nothing is compared. The next
  run on `main` records a list for the new commit.
- A case skipped because the run's time budget ran out (XSLT 3.0): the run
  may have become slower.
- Fewer holdout cases pass than on `main`. Holdout cases are never named.
- On `main` itself, cases lost since the previous `main` run: `main` is
  never failed after the fact, but the warning points at the merge that
  needs a fix.

## When the guard fails your pull request

Open the job's run summary to see which cases broke. Fix the change, or,
if `main` moved after your run started and the case was newly fixed there,
merge the latest `main` and push again. Never edit, skip or filter a test
case to make the guard pass (CLAUDE.md). If a case looks wrong or flaky,
report it to the maintainer.

## Running it locally

```sh
cargo build --release -p urdr-qt3-runner --bin urdr-qt3
target/release/urdr-qt3 --spec XQ31 --select visible --out before/XQ31   # on main
python3 scripts/conformance-guard.py record before before.txt
target/release/urdr-qt3 --spec XQ31 --select visible --out after/XQ31    # on your branch
python3 scripts/conformance-guard.py compare before.txt after
```
