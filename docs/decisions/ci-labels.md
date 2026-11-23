# CI labels

Taken on 20 Nov 2026.

Labels on a pull request add costly CI checks that do not run by default: `ci: windows`, `ci: bench`, `ci: fuzz`, `ci: simulation` and `ci: everything` (`.github/workflows/extras.yml`, `docs/ci.md`).

The everyday QT3 report, XSLT 3.0 report, TypeScript client and `cargo deny` jobs run on a pull request only when the change touches what they check, worked out from the changed files and the crate dependency graph (`scripts/ci-select.py`). The `ci: qt3`, `ci: xslt30`, `ci: typescript` and `ci: deny` labels force them. Pushes to `main` run everything. The test job builds the storage crates with light optimisation, which cut the build-and-test time by about 30% in a local measurement. Running only the tests of changed crates was rejected: tests linked through files or the server would be missed, and a broken `main` blocks every open pull request.

- A label stays in force: each push reruns its checks while the label is on, so a green result always belongs to the commit being merged. The alternative, a label that runs once and removes itself, was cheaper but could leave a green Windows result for an older commit.
- Labels only add checks. Labels that skip everyday checks were rejected, because anyone, including an agent, could hide a failure and still merge once green.
- The extra checks live in their own workflow and are never required status checks. A required check from a workflow that does not start blocks merging forever.
- There is no macOS label. macOS minutes cost 10x, so macOS stays in `release.yml` only (a `v*` tag, or started by hand).
- `ci.yml` does not react to a label being added, so labelling never restarts the everyday checks. It reads the `ci: …` labels only when a push starts it.

This changes the CI rules in `docs/ci.md`: pull requests no longer run the QT3 report, TypeScript client and `cargo deny` jobs for every code change.
