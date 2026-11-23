- `urdr-protocol`: protocol 1.6 stores and fetches binary resources:
  `StoreDocument.kind` and `ResourceDone.kind`, also in transactions. The
  Rust client gains `store_binary_if` and `retrieve`, `urdr shell` gains
  `\store-binary` (and `\get` fetches either kind), and the TypeScript
  client gains `storeBinary` and `retrieve` (decision `binary-store`).
