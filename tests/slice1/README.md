# Phase 1, slice 1 scenario

The end-to-end scenario from `docs/work-packages/phase-1.md` (decision 28): the TypeScript client stores the Haller fixture in a live `urdr` server over TLS, queries it, fetches it back and does both again after the server is killed and restarted.

```sh
cargo build -p urdr-server
npm --prefix clients/typescript ci
npm --prefix clients/typescript run build
node --test tests/slice1/scenario.mjs
node --test tests/slice1/http.mjs   # the same steps over the HTTP API
```

Status: all five steps pass. The restart kills the server with `SIGKILL`, so step 5 also checks crash recovery. CI runs this scenario in the `TypeScript client` job, and `release.yml` runs it against the Docker image: with `URDR_DOCKER_IMAGE=IMAGE` the scenario runs the server with `docker run` (Linux only), mounting the data directory at `/data`.

Step 4 compares the fetched document with the fixture after making the whitespace a parser does not report uniform (inside tags, between top-level nodes): that is the round trip architecture invariant 21 promises.
