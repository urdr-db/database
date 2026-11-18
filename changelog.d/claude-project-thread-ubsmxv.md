- `urdr-nodestore`: add ORDPATH labels with a byte-aligned, order-preserving
  encoding (P1-11, slice 1).
- `urdr-txn`: add snapshot-isolation transactions over undo pages and a
  transaction status array, with group commit, rollback on abort and after
  a crash, and a crash suite (P1-10, slice 1).
- `urdr-storage-api`: add the undo and transaction status page types behind
  the incompatible feature flag `INCOMPAT_MVCC_UNDO` (P1-10).
- `urdr-nodestore`: store documents as chunks with a label directory, keep
  declarations, entity references and CDATA exactly, and read documents
  back as a `TreeSource` (P1-12, slice 1).
- `urdr-catalog`: add transactional collections, XML documents and binary
  resources (P1-13, slice 1).
