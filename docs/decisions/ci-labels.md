# CI labels

Taken on 20 Nov 2026.

Labels on a pull request add costly CI checks that do not run by default: `ci: windows`, `ci: bench`, `ci: fuzz`, `ci: simulation` and `ci: everything` (`.github/workflows/extras.yml`, `docs/ci.md`).

- A label stays in force: each push reruns its checks while the label is on, so a green result always belongs to the commit being merged. The alternative, a label that runs once and removes itself, was cheaper but could leave a green Windows result for an older commit.
- Labels only add checks. Labels that skip everyday checks were rejected, because anyone, including an agent, could hide a failure and still merge once green.
- The extra checks live in their own workflow and are never required status checks. A required check from a workflow that does not start blocks merging forever.
- There is no macOS label. macOS minutes cost 10x, so macOS stays in `release.yml` only (a `v*` tag, or started by hand).
- `ci.yml` does not react to labels, so labelling never restarts the everyday checks.

This adds to the CI cost rules in `docs/ci.md`; it changes none of them.
