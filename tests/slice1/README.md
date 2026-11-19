# Phase 1, slice 1 scenario

The end-to-end scenario from `docs/work-packages/phase-1.md` (decision 28): the TypeScript client stores the Haller fixture in a live `urdr` server over TLS, queries it, fetches it back and does both again after the server is killed and restarted.

```sh
cargo build -p urdr-server
npm --prefix clients/typescript ci
npm --prefix clients/typescript run build
node --test tests/slice1/scenario.mjs
```

Status: steps 1 to 4 pass. Step 5 (restart) fails until the engine stores data on disk through the catalog and node store (P1-12, P1-13); the server keeps data in memory until then. CI runs this scenario from the pull request that makes it pass. Until then, `clients/typescript/live/` runs steps 1 to 4 against a live server in CI.
