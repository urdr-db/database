# Working on Urdr

Urdr is built mostly by AI coding agents. These are the rules for every agent session in this repository.

## Before you start

1. Read `ARCHITECTURE.md`. Its layers and invariants are binding.
2. Find your work package in `docs/work-packages/`. Each package states its crate, its acceptance tests and what it must not touch. Stay inside that scope.
3. If the package is ambiguous, or the work would break an invariant or cross a layer boundary, stop and ask rather than guess.

## Commands

```sh
cargo build --workspace
cargo test --workspace
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo xtask check-layers        # layer and unsafe-code rules
cargo xtask check-parity        # every protocol field lists its tools
```

All six must pass before you open a pull request. CI runs them on Linux, macOS and Windows, plus `cargo deny check`.

## Rules

- **Tests define done.** A work package is finished when its acceptance tests pass, not when the code looks complete.
- **Never weaken tests.** Do not edit, skip, filter or special-case conformance catalogs (QT3, XQUF, Full Text, XSLT 3.0 test suites) or the holdout tests. Do not add `#[ignore]` to make CI green. If a test looks wrong, report it.
- **Every tool gets the feature.** A package that adds a protocol request also adds the `urdr shell` command (or `urdr` subcommand) and the `urdr-client` method, covered by its acceptance tests. The TypeScript client and Studio alone are not done (decision `tool-parity`). A new request, option or answer field also gets its line in `docs/parity/protocol-fields.txt`, saying for the shell, Rust, TypeScript, Studio and HTTP `yes`, `n/a` or `gap` (decision `tool-parity-check`). Before you open the pull request, check:
  - the shell, Rust client and TypeScript client send every new field, and show every new answer field;
  - Studio offers it, or you filed the Studio part as follow-up work in urdr-db/studio;
  - a feature that changes no protocol field but changes what tools show (a new kind of message, a new log or error detail) is shown by each tool too;
  - the HTTP API has it, unless decision `http-scope` leaves it out.
- **No test-specific code paths.** Code must not detect that it is running a particular test.
- **Respect layers.** Add a dependency only on a crate in your own or a lower layer. Update `layers.txt` only as part of a package that says so.
- **No `unsafe`** outside `urdr-storage-page`, `urdr-bufmgr` and `urdr-io`, apart from the glue `wasm-bindgen` generates in `urdr-validate-wasm` (decision `offline-validation`). Inside them, every `unsafe` block needs a `// SAFETY:` comment and test coverage.
- **New dependencies** must be maintained, widely used, and have a license on the `deny.toml` allowlist. Prefer the crates listed in the plan (quick-xml, tantivy, tokio, rustls, icu4x, regex, serde_json, bumpalo, crossbeam, rayon, proptest, criterion).
- **Errors, not panics**, in library code. Use W3C error codes for query errors.
- **Docs move with code.** Update rustdoc and `docs/` in the same change, and add one changelog fragment in `changelog.d/` (see its README). Never edit `CHANGELOG.md` directly.
- **Small pull requests.** One work package, or one coherent part of one, per pull request.

## Studio lives in its own repository

Urðr Studio (the web app, the offline app and the desktop app) is built and released in [urdr-db/studio](https://github.com/urdr-db/studio), which pins this repository as a git submodule (decision `studio-repository`). It builds the TypeScript client, the WebAssembly validator and the user guide from that pinned commit. Never add or change anything in the server, engine, protocol or storage just for Studio without the maintainer's approval. A change Studio needs goes here in its own pull request; once it merges, Studio moves its pin. The Studio part of "Every tool gets the feature" is a follow-up pull request in urdr-db/studio. The Docker image with Studio carries the Studio release named in `studio.lock`.

## Changes that need the maintainer's review

Open the pull request and wait for review before merging any change to:
- the on-disk format, WAL, buffer manager or MVCC (`urdr-storage-*`, `urdr-wal`, `urdr-bufmgr`, `urdr-io`, `urdr-txn`, `urdr-nodestore`);
- permissions, authentication or the sandbox (`urdr-security`);
- the wire protocol spec (`spec/protocol`);
- `ARCHITECTURE.md`, `CLAUDE.md`, `layers.txt`, `deny.toml` or CI.

Everything else may merge once CI is green.

## Commit messages

Imperative subject under 72 characters, prefixed with the main crate when there is one: `urdr-xq-syntax: parse FLWOR window clauses`. Reference the work package ID (for example `P0-07`) in the body.
