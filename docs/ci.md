# Continuous integration

GitHub Actions bills macOS minutes at 10x and Windows minutes at 2x the Linux rate on private repositories. To keep usage down, CI runs almost everything on Linux and runs macOS and Windows only for releases.

| Workflow | When | Runners | Jobs |
|---|---|---|---|
| `ci.yml` | Every pull request and push to `main` | Linux | Format, clippy, layers; tests; QT3 report; MSRV; `cargo deny`; TypeScript client; clippy cross-checks for Windows and macOS; changelog fragment (pull requests only) |
| `nightly.yml` | Daily at 01:41 UTC, or on demand | Linux | Fuzzing (`xq_lexer`, `xq_parser`, 10 minutes each) |
| `bench.yml` | Daily at 02:17 UTC, or on demand | Linux | Benchmarks, archived to the `bench-results` branch |
| `conflicts.yml` | Every push to `main`, and every push to a pull request | Linux, no build | Labels pull requests that conflict with their base branch (see below) |
| `release.yml` | A pushed `v*` tag, or on demand | Linux, macOS, Windows | `cargo test --workspace` with the QT3 suite; release binaries, the Docker image (tested with the slice 1 scenario) and the npm package; for a tag, a draft release and the image on GHCR (see `docs/releasing.md`) |

## Rules in `ci.yml`

- **Cancel superseded runs.** A new push to a pull request cancels that pull request's older run, and a new push to `main` (a merge) cancels the older `main` run. The newer run tests everything the older one would have, since it contains that commit too. The only loss is a result, and a QT3 chart point, for the skipped commit itself. `release.yml`, `nightly.yml`, `simulation.yml` and `bench.yml` are never cancelled this way.
- **Skip documentation-only changes.** If a change touches only Markdown files, `docs/`, `changelog.d/` or licence files, the build and test jobs are skipped. Skipped jobs count as passed for required status checks. The changelog fragment check still runs on every pull request.
- **Run tests side by side.** The test job uses [cargo-nextest](https://nexte.st), which runs the tests of every crate in parallel, while `cargo test` runs one crate's test binary at a time and leaves most of the runner's cores idle behind a slow simulation. Each test runs in its own process. The long crash simulations start first (see `.config/nextest.toml`). Documentation examples, which nextest does not run, follow with `cargo test --workspace --doc`. Locally, `cargo test --workspace` still works and runs the same tests.
- **Two test runners.** The tests need about 9 minutes of CPU, and a private repository's runner has 2 cores. `Build tests` compiles every test binary once into a nextest archive and runs the documentation examples; two `Test (ubuntu-latest, N/2)` jobs download the archive and each run half of the tests (`--partition hash:N/2`, split by a hash of the test name). `Test (ubuntu-latest)` passes only when the build and both halves pass, so branch protection keeps the same required check.
- **Smaller debug info.** `CARGO_PROFILE_DEV_DEBUG=line-tables-only` keeps file and line numbers in backtraces but drops full debugger info, which makes test builds link faster and the cached `target/` directory about 40% smaller.
- **Time and memory limits.** Every job in every workflow has a `timeout-minutes` limit, so a hang ends the job instead of holding a runner for GitHub's default of six hours. The QT3 run is capped at about 5 GB of memory: a query that builds a huge sequence would otherwise fill the runner's 7 GB, and the machine then swaps so hard that even cancelling the job takes tens of minutes. With the cap such a run fails within seconds. In the test job, nextest kills any single test that runs longer than 5 minutes (`.config/nextest.toml`, `ci` profile).
- **Keep artifacts and caches small.** QT3 reports from `main` are kept for 7 days (the long-term trend lives in the chart notebook); everything else, including pull request QT3 reports, benchmark files (also archived on the `bench-results` branch), fuzz crash inputs and release build outputs, for 1 day. Download a fuzz crash input the day it is found. Only runs on `main` save the Rust build cache; pull requests restore it but never write their own, so the 10 GB cache allowance is not filled with short-lived pull request caches that push out `main`'s.
- **Cross-check other platforms on Linux.** `cargo clippy --target x86_64-pc-windows-msvc` and `--target aarch64-apple-darwin` compile and lint platform-specific code (such as IOCP in `urdr-io`) without running it. A test failure that only shows up on macOS or Windows is caught at release time, not on the pull request. Crates that link the `ring` TLS library (`urdr-server` so far) are left out of this job, because `ring` compiles C code that needs the target's system headers; `release.yml` builds and tests them on real macOS and Windows runners.

## Merge-conflict labels

`conflicts.yml` keeps the `has conflicts` label in step with each open pull request. After a push to `main` it checks every open pull request against `main`; after a push to a pull request it checks only that one. When a pull request starts to conflict, it gets the label and one comment asking its author to merge the latest `main`. Agent threads watch their pull requests, so the comment is what tells them to merge. Once the conflicts are gone the label comes off, without another comment. If the pull request conflicts again later, it gets a new comment.

The job does not check out or build anything; it only asks the GitHub API, so it costs well under a minute per run. It uses `pull_request_target`, so it runs the copy of the workflow on `main` and never runs code from the pull request.

To run the macOS and Windows tests before a release, for example after changing `urdr-io`, start **Release** by hand from the Actions tab (`workflow_dispatch`).
