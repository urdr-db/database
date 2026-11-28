# CI runs the Rust tests in four parts

Taken on 28 Nov 2026.

The Rust tests in `ci.yml` run in four jobs at the same time instead of one. A `Build tests` job compiles every test program once and packs them into a single file (`cargo nextest archive`). Four `Test (part N of 4)` jobs download that file and each run a quarter of the tests (`cargo nextest run --partition slice:N/4`); the documentation examples run in their own job alongside. The `Test (ubuntu-latest)` job, which branch protection requires, passes only when all of them passed, and lists the crates that passed for decision `ci-skip-passed`. A crate counts as passed only when every part sent its report. How it works is in `docs/ci.md`, "Split the tests into four parts".

Why: by 28 Nov one job built and ran all 2,713 tests in about 23 minutes (6 to build, 13 to run, under a minute of documentation examples), against its 25-minute limit; pull request 838 timed out. Raising the limit alone would only postpone that.

Options not taken: each part compiling its own copy of the tests (about 3 minutes faster, but it pays the 6-minute build four times and needs four times the disk); splitting by crate (one crate, `urdr-xq-exec`, holds a fifth of the tests and most of the slow ones, so the parts would be uneven and need rebalancing as tests are added); only raising the time limit. An earlier trial measured two parts slower than one (6.5 against 5 minutes), because the build was most of the time then; the tests now take twice as long as the build.

This updates decision `ci-skip-passed`.
