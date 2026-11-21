# CI split between Rust and TypeScript

Taken on 21 Nov 2026.

A pull request runs the Rust jobs (format, clippy and layers; the clippy cross-checks; the tests; MSRV) only when it changes something besides documentation, the TypeScript client (`clients/typescript/`), Urðr Studio (`clients/studio/`), the slice 1 Node scenarios (`tests/slice1/`) and the Docker files. No Rust build or test reads those. The TypeScript client job, which builds the server itself for its live tests, still runs for them. Any file no rule names counts as Rust, so a new kind of file is tested until a rule says otherwise.

The TypeScript client job runs for Rust changes only when a crate the client sees directly changes: `urdr-protocol`, `urdr-server`, `urdr-http-api`, `urdr-engine`, `urdr-security` or `urdr-xml-serialize`. Before, any crate the server depends on ran it, which is nearly every crate. A change deeper in the engine reaches the client only through these crates, and the push to `main` runs the job either way.

Two smaller fixes come with it. Files under `docs/` other than Markdown and images now count as code, because a Rust test reads `docs/http-api.openapi.json`. And `docs/guide/` runs the TypeScript job, because Studio builds the user guide into its Guides page.

Measured on the 35 pull requests before this decision, the Studio-only ones spent about 150 of their 220 billed Linux minutes on Rust jobs, and their checks took about 8 minutes instead of under 3. The `ci: everything` label still runs every job on any pull request.

This updates decision `ci-labels` and the CI rules in `docs/ci.md`.
