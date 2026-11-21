# Changelog fragments

Pull requests do not edit `CHANGELOG.md`. Each pull request adds one file here instead, so parallel pull requests never conflict.

- **Name:** `changelog.d/<branch-name>.md`, with `/` in the branch name replaced by `-` (for example `changelog.d/p0-10-parser.md`). One file per pull request.
- **Content:** one or more Markdown bullets, each starting with `- ` and the main crate in backticks, plus the work package ID where there is one. Continuation lines are indented by two spaces.

```markdown
- `urdr-xq-syntax`: parse XQuery 3.1 FLWOR window clauses (P0-10).
```

CI runs `cargo xtask changelog-check origin/main` on every pull request. It fails if no fragment is added, if a fragment is not bullet text, or if `CHANGELOG.md` is edited.

At release, the maintainer runs `cargo xtask changelog-release <version>`, which moves all fragments into a new section of `CHANGELOG.md` and deletes them. A pull request that deletes fragments this way needs no fragment of its own.
