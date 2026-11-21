- `urdr-catalog`: a bulk import can defer a collection's value index
  (decision `bulk-import`, the one exception to invariant 9 in
  `ARCHITECTURE.md`). `Catalog::defer_value_index` marks it: documents
  are then stored without value entries and lookups in the collection
  use the path index. `Catalog::build_value_indexes` builds every
  deferred index from its documents in one step, and `Catalog::open`
  builds what a crash left deferred. `CollectionInfo` reports it with
  `values_deferred` and `has_value_index`. `urdr-txn`: `Rebuild::finish`
  holds transactions off until the rebuild is dropped.
