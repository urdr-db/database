# Conformance guard

Taken on 24 Nov 2026 by Martin.

A pull request fails when a QT3 or XSLT 3.0 test case that passes on `main`
no longer passes. Until now both reports only measured a pass rate, so a
change could break hundreds of cases and still merge with green checks.

The list of passing cases is not kept in the repository. Every run on
`main` uploads it as a CI artifact (`qt3-passing`, `xslt30-passing`, kept
for 30 days), and a pull request compares itself with the newest one,
preferring the run for its own base commit. That needs no bot commits, no
push rights for CI, and no file that every engine pull request would
change and conflict on. If no run on `main` is left within 30 days, the
check warns and passes.

- Holdout cases stay counts only: a lower holdout count warns but never
  fails, since naming the cases would reveal the holdout.
- Cases skipped because the run's time budget ran out warn, not fail.
- When the suite commit changes, test names may change too, so that run
  warns and compares nothing; the next `main` run records the new list.
- On `main` itself the guard only warns, then records the new baseline.
- The W3C catalogs are never edited and nothing is filtered or skipped
  (CLAUDE.md, "Never weaken tests").

Other options considered: a list file in the repository updated by CI
commits to `main` (durable, but needs push rights and adds bot commits),
or updated by each pull request (reviewable, but nearly every engine pull
request would conflict on one large file); failing only when the pass rate
drops by more than a margin (simpler, but small breakages pass).
