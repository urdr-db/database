# Studio stays out of the core, and moves to its own repository later

Taken on 24 Nov 2026. Replaced on 30 Nov 2026 by decision
`studio-repository`: Studio now lives in urdr-db/studio.

Urðr Studio stays in this repository for now, in `clients/studio`, but a
pull request that changes it must not also change the database core
(`crates/`, `spec/`). The CI check *Studio boundary*
(`.github/workflows/studio-boundary.yml`) fails such a pull request. A
core change Studio needs goes in its own pull request, which the
maintainer reviews; for a mixed one, only a `studio: core approved` label
that the maintainer adds lets it through. The TypeScript client, docs and
other files may change together with Studio.

Chosen by the maintainer over moving Studio to its own repository now.
A move works today, since the server only serves a folder of built files
(decision `studio-serving`), but Studio still uses the TypeScript client
from the folder next to it, builds its Guides page from `docs/guide`,
runs its end-to-end tests on a `urdr` built here, and is built by the
Dockerfile and the release workflow. Moved now, about one Studio change
in five, which also changes the client or the core, would need a client
release before the Studio change. The move is to be weighed again when
the protocol and client settle, around the public 1.0.
