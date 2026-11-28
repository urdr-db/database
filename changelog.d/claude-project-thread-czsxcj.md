- CI: the Rust tests are built once and run in four parts at the same time,
  so a full run no longer hits the test job's time limit (decision
  `ci-test-parts`, `docs/ci.md`).
