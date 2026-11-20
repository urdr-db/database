- `urdr-index`: nodes of one document with the same path and folded value
  share one value index entry, and document IDs in its keys take only
  their significant bytes; an index of the older layout is rebuilt when
  the catalog opens (decision `value-index-lists`, P1-14b).
