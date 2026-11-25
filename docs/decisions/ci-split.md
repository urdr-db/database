# CI split between Rust and TypeScript

Taken on 21 Nov 2026.

A pull request runs the Rust jobs (format, clippy and layers; the clippy cross-checks; the tests; MSRV) only when it changes something besides documentation, the TypeScript client (`clients/typescript/`), Urðr Studio (`clients/studio/`), the slice 1 Node scenarios (`tests/slice1/`) and the Docker files. No Rust build or test reads those. The TypeScript client job, which builds the server itself for its live tests, still runs for them. Any file no rule names counts as Rust, so a new kind of file is tested until a rule says otherwise.

Rust changes still run the TypeScript client job whenever `urdr-server` or a crate it depends on changes. Running it only for the crates the client talks to directly (protocol, server, HTTP API, engine, security, serializer) would save 2 to 3 billed minutes per Rust pull request, but a deeper engine bug that breaks the client would then show up only after the merge. The job runs alongside the tests, so it does not make anyone wait longer.

Two smaller fixes come with it. Files under `docs/` other than Markdown and images now count as code, because a Rust test reads `docs/http-api.openapi.json`. And `docs/guide/` runs the TypeScript job, because Studio builds the user guide into its Guides page.

Measured on the 35 pull requests before this decision, the Studio-only ones spent about 150 of their 220 billed Linux minutes on Rust jobs, and their checks took about 8 minutes instead of under 3. The `ci: everything` label still runs every job on any pull request.

This updates decision `ci-labels` and the CI rules in `docs/ci.md`.

Decision `studio-e2e-scope` (25 Nov 2026) narrows this: deeper crates keep the TypeScript client's tests but no longer run Studio's browser tests on pull requests.
