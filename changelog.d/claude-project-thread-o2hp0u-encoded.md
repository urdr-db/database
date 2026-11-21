- `urdr-nodestore`: read a document's chunks as stored with
  `NodeStore::read_encoded`, and decompress and decode them on any thread
  with `EncodedDocument::decode`, given the names from
  `NodeStore::name_table`, so index builds can decode documents on several
  threads (decision `parallel-builds`; performance lane after P1-33).
