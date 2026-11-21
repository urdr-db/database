# The server serves Studio from a folder named in its configuration

Taken on 21 Nov 2026, for track ST (work package ST-05).

`urdr serve --studio DIR`, or `dir` under `[studio]` in `urdr.toml`,
serves a built Urðr Studio under `/studio/` on the server's port. The
server reads the folder once, when it starts, and answers only for the
files it found then. Without the setting there is no Studio and
`/studio/` belongs to the HTTP API like any other path.

A browser sends any request on a connection it keeps open, so Studio's
files are answered on every connection, also one the HTTP API has
taken over after a request for another path (such as Chrome's
`/.well-known/` request when DevTools is open). In 0.1.0 and 0.1.1
such a connection answered `/studio/` with the API's `urdr:HTTP0003`.

The Docker image builds Studio and starts the server with it, and each
release attaches `urdr-studio-VERSION.zip` for the binaries.

Chosen by the maintainer over building Studio into the `urdr` binary,
which would make every Rust build need Node and an npm build first, and
would tie Studio's updates to the server's.
