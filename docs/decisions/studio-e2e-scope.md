# Studio browser tests only for Studio-facing changes

Taken on 25 Nov 2026.

On a pull request, Urðr Studio's browser (end-to-end) tests run only when something Studio shows may have changed: `clients/studio/`, `clients/typescript/`, `spec/protocol/`, `docs/guide/`, or one of the crates `urdr-server`, `urdr-http-api`, `urdr-protocol`, `urdr-engine`, `urdr-security`, `urdr-xml-serialize` and `urdr-validate-wasm` itself (`STUDIO_CRATES` in `scripts/ci-select.py`). A change only inside a deeper crate, such as the XQuery compiler and evaluator, the XDM, XSLT or storage, still runs the rest of the TypeScript client job: its unit tests, its live tests against a real server (about 20 seconds) and the slice 1 scenarios. Pushes to `main` run every test, so a break the pull request missed shows up there within about 15 minutes of the merge. The `ci: typescript` and `ci: everything` labels run the browser tests on any pull request.

Why: when decision `ci-split` kept the whole TypeScript job for every crate the server uses, that cost 2 to 3 billed minutes per Rust pull request. By 25 Nov the Studio suite had grown to 96 tests, run one at a time, and the job took about 12.5 minutes, 10 of them for building Studio, installing Chromium and the browser tests. The Rust test job takes about 14 minutes and runs at the same time, so the browser tests never made a Rust pull request wait longer, but they cost about 10 billed minutes on each engine-only run.

Options not taken: a smoke subset of browser tests for engine-only changes (tagging tests and keeping the tags up to date); skipping the whole TypeScript job (loses the cheap live tests for about 2 more minutes saved); keeping every test on every such pull request.

This updates decision `ci-split`.

## Update, 26 Nov 2026: not on pull request pushes

Studio's browser tests no longer run on ordinary pull request pushes at all, whatever changed. They run on a push to `main` (a merge) only when it changes something Studio is built from or talks to: `clients/studio/`, `clients/typescript/`, `spec/protocol/`, `docs/guide/`, or the crates `urdr-server`, `urdr-http-api`, `urdr-protocol` and `urdr-validate-wasm` (`STUDIO_PATHS` and `STUDIO_CRATES` in `scripts/ci-select.py`). They also run in `release.yml` before a release that ships Studio or the npm package, and on demand: the `ci: typescript` or `ci: everything` label on a pull request, or Actions › Studio browser tests › Run workflow (`studio-e2e.yml`) on any branch or commit. The rest of the TypeScript job (unit and live tests, slice 1 scenarios) still runs on pull requests as before.

Why: the maintainer found them too slow for every push; about 10 of the job's 12 minutes go to building Studio, installing Chromium and the browser tests.

Cost: a change that breaks Studio is found after it merges, by the `main` run that follows, not on the pull request; and an engine, XQuery, XSLT or storage change that breaks Studio is found only at the next release or a run by hand. Threads changing Studio, the TypeScript client or the protocol should add `ci: typescript` before merging.
