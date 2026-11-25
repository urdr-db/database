- `urdr-nodestore`: `StoredDocument::to_xml` writes a stored document as
  XML text straight from its records, without first copying every name
  and string into a list of parser events. The engine returns stored
  documents with it; the text is byte for byte what it was (performance
  review finding R6).
- `urdr-xml-serialize`: `EventWriter` writes what `write_events` writes,
  one event at a time and from borrowed strings; text and attribute
  values are escaped a run of characters at a time.
