- CI: Urðr Studio's browser tests no longer run on pull request pushes; they
  run on every merge to `main`, before releases, with the `ci: typescript`
  label, and on demand from the new `studio-e2e.yml` workflow (decision
  `studio-e2e-scope`).
