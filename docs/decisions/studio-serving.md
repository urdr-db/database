# The server serves Studio from a folder named in its configuration

Taken on 21 Nov 2026, for track ST (work package ST-05).

`urdr serve --studio DIR`, or `dir` under `[studio]` in `urdr.toml`,
serves a built Urðr Studio under `/studio/` on the server's port. The
server reads the folder once, when it starts, and answers only for the
files it found then. Without the setting there is no Studio and
`/studio/` belongs to the HTTP API like any other path.

The Docker image builds Studio and starts the server with it, and each
release attaches `urdr-studio-VERSION.zip` for the binaries.

Chosen by the maintainer over building Studio into the `urdr` binary,
which would make every Rust build need Node and an npm build first, and
would tie Studio's updates to the server's.
