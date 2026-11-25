# CI skips what already passed with the same code

Taken on 25 Nov 2026.

On a pull request, CI no longer reruns a test group that already passed with exactly the same code, on this pull request or on `main`. Each crate's tests, the QT3 report, the XSLT 3.0 report, the TypeScript client job and Studio's browser tests are separate units. Each gets a hash of every file it can read (its crates, the workspace crates they depend on, and the files outside `crates/` that any build or test may read); a unit whose hash passed before is skipped. The list of what passed lives in the Actions cache, written by a last `Record what passed` job. Pushes to `main` run everything and refresh the list; the `ci: everything` label runs everything on a pull request. How it works is in `docs/ci.md`, "Skip what already passed".

Why: on 25 Nov, with four or five threads merging, CI ran 100 times in 8 hours for 27 pull request branches, about 4 runs each. A full run of an engine pull request took about 16 minutes and about 40 billed minutes (tests 16, TypeScript client 10.5, XSLT 3.0 7, QT3 4), and every push and every merge of `main` paid it again, even for a two-line fix far from most of the tests.

Risks: a test that reads a file its hash does not cover would be skipped wrongly. The hash covers everything outside `crates/` except documentation, the TypeScript client, Studio, the desktop app, the slice 1 scenarios and the Docker files, and `main` reruns everything after each merge, so such a miss shows up there. A flaky test that passed once stays skipped until its code changes.

Options not taken: GitHub's merge queue (not offered for private repositories owned by a personal account); running the full suite only when a pull request is about to merge (later feedback, a label to manage); a quick check on each push with the full suite before merging.

This updates decisions `ci-labels` and `ci-split`. Separately, `extras.yml` now cancels a pull request's older runs on a new push, as `ci.yml` already did.
