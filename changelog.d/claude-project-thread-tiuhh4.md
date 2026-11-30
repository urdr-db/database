- `ci`: the nightly and weekly runs (fuzzing, coverage, crash simulations,
  benchmarks, the 1 GB dictionary run and the BaseX/eXist-db comparison) no
  longer run on a schedule; start them by hand from the Actions tab. The
  security advisories check moved to its own `security.yml`, also on
  demand; Dependabot security alerts cover new advisories in between. `docs/releasing.md` now lists the long runs to start
  by hand before each release.
