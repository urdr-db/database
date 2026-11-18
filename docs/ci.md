# Continuous integration

GitHub Actions bills macOS minutes at 10x and Windows minutes at 2x the Linux rate on private repositories. To keep usage down, CI runs almost everything on Linux and runs macOS and Windows only for releases.

| Workflow | When | Runners | Jobs |
|---|---|---|---|
| `ci.yml` | Every pull request and push to `main` | Linux | Format, clippy, layers; tests; QT3 report; MSRV; `cargo deny`; TypeScript client; clippy cross-checks for Windows and macOS; changelog fragment (pull requests only) |
| `nightly.yml` | Daily at 01:41 UTC, or on demand | Linux | Fuzzing (`xq_lexer`, `xq_parser`, 10 minutes each) |
| `bench.yml` | Daily at 02:17 UTC, or on demand | Linux | Benchmarks, archived to the `bench-results` branch |
| `release.yml` | A pushed `v*` tag, or on demand | Linux, macOS, Windows | `cargo test --workspace` with the QT3 suite |

## Rules in `ci.yml`

- **Cancel superseded runs.** A new push to a pull request cancels that pull request's older run. Pushes to `main` are never cancelled.
- **Skip documentation-only changes.** If a change touches only Markdown files, `docs/`, `changelog.d/` or licence files, the build and test jobs are skipped. Skipped jobs count as passed for required status checks. The changelog fragment check still runs on every pull request.
- **Cross-check other platforms on Linux.** `cargo clippy --target x86_64-pc-windows-msvc` and `--target aarch64-apple-darwin` compile and lint platform-specific code (such as IOCP in `urdr-io`) without running it. A test failure that only shows up on macOS or Windows is caught at release time, not on the pull request. Crates that link the `ring` TLS library (`urdr-server` so far) are left out of this job, because `ring` compiles C code that needs the target's system headers; `release.yml` builds and tests them on real macOS and Windows runners.

To run the macOS and Windows tests before a release, for example after changing `urdr-io`, start **Release tests** by hand from the Actions tab (`workflow_dispatch`).
