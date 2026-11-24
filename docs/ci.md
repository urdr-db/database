# Continuous integration

GitHub Actions bills macOS minutes at 10x and Windows minutes at 2x the Linux rate on private repositories. To keep usage down, CI runs almost everything on Linux and runs macOS and Windows only for releases.

| Workflow | When | Runners | Jobs |
|---|---|---|---|
| `ci.yml` | Every pull request and push to `main` | Linux | Format, clippy, layers; tests; QT3 report, XSLT 3.0 report, `cargo deny` and TypeScript client when the change needs them (see below); MSRV; clippy cross-checks for Windows and macOS; changelog fragment (pull requests only) |
| `nightly.yml` | Daily at 01:41 UTC, or on demand | Linux | Fuzzing (`xq_lexer`, `xq_parser`, `xml_parser`, `frame_decoder`, `login_messages`, 10 minutes each); security advisories for the Rust dependencies (`cargo deny check advisories`) and for what the TypeScript client and Studio ship (`npm audit`), which the pull-request check sees only when a manifest or lock file changes; test coverage of the Rust workspace and the TypeScript client, charted (`docs/testing/coverage.md`) |
| `bench.yml` | Daily at 02:17 UTC, or on demand | Linux | Benchmarks, archived to the `bench-results` branch |
| `compare.yml` | Saturdays at 03:17 UTC, or on demand | Linux, with Java and Docker | Speed and size against BaseX and eXist-db at 100 MB (`docs/testing/comparison.md`), archived to the `bench-results` branch |
| `extras.yml` | A pull request with a `ci: …` label (see below) | Linux, Windows | Only what the labels ask for: Windows tests, benchmarks, fuzzing, crash simulations; QT3, XSLT 3.0, TypeScript or `cargo deny` the moment their label is added |
| `ci-labels.yml` | When it changes on `main`, or on demand | Linux, no build | Creates the `ci: …` labels |
| `conflicts.yml` | Every push to `main`, and every push to a pull request | Linux, no build | Labels pull requests that conflict with their base branch (see below) |
| `release.yml` | A pushed `v*` tag, or on demand | Linux, macOS, Windows | `cargo test --workspace` with the QT3 suite; release binaries, the Docker image (tested with the slice 1 scenario) and the npm package; for a tag, a draft release and the image on GHCR (see `docs/releasing.md`) |

## Rules in `ci.yml`

- **Cancel superseded runs.** A new push to a pull request cancels that pull request's older run, and a new push to `main` (a merge) cancels the older `main` run. The newer run tests everything the older one would have, since it contains that commit too. The only loss is a result, and a QT3 chart point, for the skipped commit itself. `release.yml`, `nightly.yml`, `simulation.yml`, `bench.yml` and `compare.yml` are never cancelled this way.
- **Skip documentation-only changes.** If a change touches only Markdown files, images under `docs/`, `changelog.d/` or licence files, the build and test jobs are skipped. Other files under `docs/` count as code, because a Rust test reads `docs/http-api.openapi.json`. Skipped jobs count as passed for required status checks. The changelog fragment check still runs on every pull request.
- **Keep Rust and TypeScript apart** (decision `ci-split`). Format, clippy and layers, the cross-checks, the tests and MSRV run only when the change touches something besides documentation, `clients/typescript/`, `clients/studio/`, `tests/slice1/`, `Dockerfile`, `.dockerignore` and `docker-compose.yml`. A Studio-only change runs the TypeScript client job, which builds the server for its live tests, and the changelog check. Any file no rule names counts as Rust.
- **Run side jobs only when the change needs them.** On pull requests, `scripts/ci-select.py` decides from the changed files and the crate dependency graph (`cargo metadata`), so new crates need no rule (decision `ci-labels`):
  - the QT3 report runs when `urdr-qt3-runner` or a crate it depends on changes;
  - the XSLT 3.0 report (`docs/testing/xslt30.md#reports-in-ci`) runs on the same changes, since its runner is part of `urdr-qt3-runner`;
  - the TypeScript client job, which also builds Urðr Studio and runs its end-to-end tests in headless Chromium, runs when `urdr-server` or a crate it depends on changes, or `clients/typescript/`, `clients/studio/`, `spec/protocol/`, `tests/slice1/` or the user guide in `docs/guide/`, which Studio builds into its Guides page;
  - `cargo deny` runs when a `Cargo.toml`, `Cargo.lock` or `deny.toml` changes;
  - a change to `Cargo.toml`, `Cargo.lock`, the toolchain file, `.cargo/`, `.config/`, `.github/` or `scripts/` runs all of them.

  The `ci: qt3`, `ci: xslt30`, `ci: typescript` and `ci: deny` labels force a job on (see below). Pushes to `main` always run every job, so anything a rule misses shows up there right after the merge. The changelog check runs on every pull request; `ci: everything` runs every job, the Rust jobs included.
- **Studio on a published server image** (`studio-image.yml`, decision `studio-docker-layer`). A pull request that changes `clients/studio/`, `clients/typescript/`, `docs/guide/`, `Dockerfile`, `Dockerfile.studio` or `.dockerignore` builds `Dockerfile.studio` onto `ghcr.io/silencesys/urdr:latest` and checks that the server in the image serves the new Studio. Run by hand (Actions › Studio image › Run workflow), it builds onto any published tag, a release candidate never tagged `latest` included, or another image, and keeps the result for a day as an artifact to `docker load`. The package is private; the workflow pulls it with its own token (`packages: read`), which may read it because this repository's release workflow pushed it.
- **Fail on lost conformance cases.** The QT3 and XSLT 3.0 jobs fail a pull request when a test case that passes on `main` no longer passes (decision `conformance-guard`, [`testing/conformance-guard.md`](testing/conformance-guard.md)). Each `main` run uploads its passing cases as the `qt3-passing` and `xslt30-passing` artifacts (30 days), which pull requests compare with; this needs `actions: read` in those jobs. On `main` the guard only warns. The pass rate itself still never fails a job.
- **Optimise the storage crates in the test job.** The crash simulations spend most of the test time inside the storage crates (`urdr-sim`, `urdr-io`, `urdr-storage-*`, `urdr-wal`, `urdr-bufmgr`, `urdr-txn`, `urdr-nodestore`). The test job builds only those with `opt-level = 1` (`.config/ci-test-profile.toml`); debug assertions and overflow checks stay on. Measured on a 4-core machine, building and testing the workspace took 155 s instead of 220 s. Optimising every crate made the tests 4x faster but the build 4x slower, and broke two tests that rely on a query being slow enough to hit a time limit. Local builds are unchanged.
- **Run tests side by side.** The test job uses [cargo-nextest](https://nexte.st), which runs the tests of every crate in parallel, while `cargo test` runs one crate's test binary at a time and leaves most of the runner's cores idle behind a slow simulation. Each test runs in its own process. The long crash simulations start first (see `.config/nextest.toml`). Documentation examples, which nextest does not run, follow with `cargo test --workspace --doc`. Locally, `cargo test --workspace` still works and runs the same tests.
- **Smaller debug info.** `CARGO_PROFILE_DEV_DEBUG=line-tables-only` keeps file and line numbers in backtraces but drops full debugger info, which makes test builds link faster and the cached `target/` directory about 40% smaller.
- **Time and memory limits.** Every job in every workflow has a `timeout-minutes` limit, so a hang ends the job instead of holding a runner for GitHub's default of six hours. The QT3 and XSLT 3.0 runs are capped at about 5 GB of memory: a query that builds a huge sequence would otherwise fill the runner's 7 GB, and the machine then swaps so hard that even cancelling the job takes tens of minutes. With the cap such a run fails within seconds. In the test job, nextest kills any single test that runs longer than 5 minutes (`.config/nextest.toml`, `ci` profile).
- **Keep artifacts and caches small.** QT3 and XSLT 3.0 reports from `main` are kept for 7 days (the long-term QT3 trend lives in the chart notebook); everything else, including pull request QT3 and XSLT 3.0 reports, benchmark files (also archived on the `bench-results` branch), fuzz crash inputs and release build outputs, for 1 day. Download a fuzz crash input the day it is found. Only runs on `main` save the Rust build cache; pull requests restore it but never write their own, so the 10 GB cache allowance is not filled with short-lived pull request caches that push out `main`'s.
- **One pinned Rust release.** Every job builds with the release in `rust-toolchain.toml` (decision `rust-toolchain-pin`), not whatever `stable` is that day, so a new Rust release cannot break CI on its own. The workflows repeat the version in `dtolnay/rust-toolchain@<version>`; the lint job runs `python3 scripts/rust-toolchain.py check` to keep them equal, and `python3 scripts/rust-toolchain.py bump <version>` moves the file and every workflow at once. Fuzzing keeps `@nightly`. The MSRV job builds with `cargo +1.95.0`, the minimum in `Cargo.toml`, since the toolchain file would otherwise win over the version it installs.
- **Monthly dependency updates.** Dependabot (`.github/dependabot.yml`, decision `dependency-updates`) opens at most two pull requests a month per ecosystem and folder: one with every minor and patch update, one with every major update. The RustCrypto crates move together; `@types/node` and TypeScript get no major updates. They run every check except the changelog fragment check, which skips pull requests opened by `dependabot[bot]`.
- **Cross-check other platforms on Linux.** `cargo clippy --target x86_64-pc-windows-msvc` and `--target aarch64-apple-darwin` compile and lint platform-specific code (such as IOCP in `urdr-io`) without running it. A test failure that only shows up on macOS or Windows is caught at release time, not on the pull request. Crates that link the `ring` TLS library (`urdr-server`, `urdr-client`, `urdr-shell` and `urdr-compare`) are left out of this job, because `ring` compiles C code that needs the target's system headers; `release.yml` builds and tests them on real macOS and Windows runners.

## Extra checks with labels

Some checks cost too much to run on every pull request, but a pull request sometimes needs them: Windows tests after a change to `urdr-io`, benchmarks after a change to a hot path. Adding a label to the pull request runs them (decision `ci-labels`):

| Label | Runs |
|---|---|
| `ci: windows` | `cargo test --workspace` and the storage crash simulations on Windows, as in `release.yml` (Windows minutes cost 2x) |
| `ci: bench` | The nightly benchmarks from `bench.yml`. Results go to the run summary and a 1-day artifact only, never to the `bench-results` branch or the chart notebook |
| `ci: fuzz` | The five fuzz targets from `nightly.yml`, 10 minutes each |
| `ci: simulation` | The 10,000-seed storage crash simulations from `simulation.yml`, on Linux |
| `ci: qt3` | The QT3 report, even when no crate it covers changed |
| `ci: xslt30` | The XSLT 3.0 report, even when no crate it covers changed |
| `ci: typescript` | The TypeScript client job, even when nothing it covers changed |
| `ci: deny` | `cargo deny`, even when no manifest or lock file changed |
| `ci: everything` | All of the above |

There is no macOS label. macOS minutes cost 10x, so macOS runs only in `release.yml`: on a `v*` tag, or when started by hand before a release.

- **Labels only add.** No label skips a check. The `ci: qt3`, `ci: xslt30`, `ci: typescript` and `ci: deny` labels force an everyday job that the change would otherwise skip: `extras.yml` runs it when the label is added, and `ci.yml` runs it on every later push while the label is on.
- **A label stays in force.** While a label is on the pull request, every push reruns its checks, so a result always belongs to the latest commit. Remove the label once the check has passed to stop paying for it; a push after that runs only the everyday checks.
- **Adding a label runs only that label's checks**, at once, without restarting the others. `ci.yml` does not react to a label being added, so labels such as `has conflicts` never restart the everyday checks; it only reads the `ci: …` labels when a push starts it.
- **Never make these checks required.** A job whose label is missing is skipped, which counts as passed. But the workflow does not run at all for a pull request without `ci: …` labels, and a required check that never starts blocks merging forever. Its copies of everyday jobs are named with "(label)" so they can't stand in for the `ci.yml` check of the same name.
- **Forks.** The checks run as ordinary pull request runs with a read-only token; pull requests from forks get no secrets. Only people with write access to the repository can add labels.
- **Agents** add a label to their own pull request when the change calls for it, for example `ci: windows` for platform-specific code in `urdr-io`.

`ci-labels.yml` creates the labels, with a colour and a description, when it changes on `main`. To add a label, add it there and to `extras.yml` (and `scripts/ci-select.py` for an everyday job).

## Merge-conflict labels

`conflicts.yml` keeps the `has conflicts` label in step with each open pull request. After a push to `main` it checks every open pull request against `main`; after a push to a pull request it checks only that one. When a pull request starts to conflict, it gets the label and one comment asking its author to merge the latest `main`. Agent threads watch their pull requests, so the comment is what tells them to merge. Once the conflicts are gone the label comes off, without another comment. If the pull request conflicts again later, it gets a new comment.

The job does not check out or build anything; it only asks the GitHub API, so it costs well under a minute per run. It uses `pull_request_target`, so it runs the copy of the workflow on `main` and never runs code from the pull request.

To run the macOS and Windows tests before a release, for example after changing `urdr-io`, start **Release** by hand from the Actions tab (`workflow_dispatch`).
