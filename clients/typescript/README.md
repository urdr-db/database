# @urdr/client

TypeScript client for Urdr. Pre-alpha; not published yet. Licensed under Apache-2.0.

So far it contains the Ratatoskr frame codec (`src/frame.ts`). The message types in `src/gen` are generated from `spec/protocol/proto`; after changing the schema, run `npm run generate` and commit the result. `npm test` runs the codec against the shared test vectors in `spec/protocol/test-vectors`.
