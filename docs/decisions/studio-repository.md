# Urðr Studio moves to its own repository, urdr-db/studio

Taken on 30 Nov 2026 by Martin. Replaces decision `studio-boundary`.

Urðr Studio (the web app, the offline app, the desktop app and their
docs) moves out of this repository into
[urdr-db/studio](https://github.com/urdr-db/studio), and this repository
moves to urdr-db/database. Both are public.

- **The core is pinned, not published.** Studio holds this repository as
  a git submodule (`core/`) fixed to one commit, and builds the
  TypeScript client, the WebAssembly validator (`urdr-validate-wasm`),
  the user guide its Guides page shows, and the `urdr` server its browser
  tests run against from that commit. Dependabot moves the pin to the
  latest `main` each day. A Studio change that needs the core first lands
  here in its own pull request, then moves the pin. The client,
  validator, language server and guide stay here, next to the protocol
  and the Rust client they must match; the VS Code extension uses them
  unchanged.
- **Own versions.** Studio has its own version numbers, starting at
  0.6.0, and says which server versions each release works with
  (`docs/compatibility.md` there). `cargo xtask set-version` no longer
  touches Studio.
- **The image takes a released Studio.** `studio.lock` names one Studio
  release and the SHA-256 of its `urdr-studio-VERSION.zip`;
  `scripts/fetch-studio.sh` downloads and checks it, and the Dockerfile's
  default target copies it in. Users still pull one image; a newer
  Studio reaches it through a pull request that changes `studio.lock`.
- **Fresh history.** Studio's repository starts with one commit; its
  history up to 0.5.2 stays here.
- **Gone from here:** `clients/studio`, `clients/desktop`, `docs/studio`,
  `Dockerfile.studio`, and the Studio workflows (`desktop.yml`,
  `studio-e2e.yml`, `studio-image.yml`, `studio-boundary.yml`) with the
  `studio: core approved` label. Decisions `studio-docker-layer` and
  `studio-e2e-scope` now apply in urdr-db/studio.

The cost, accepted: about a third of the Studio changes in the week
before the move also changed the client or the core. Each such change is
now two pull requests, the core one here first.
