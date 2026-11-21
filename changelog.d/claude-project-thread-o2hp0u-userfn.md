- `urdr-engine`: a query that calls functions it declares itself still
  reads only the parts of documents its index lookups found, when every
  declared function's body only steps down too (decision
  `partial-reads`). Before, any call of a declared function made it read
  whole documents.
