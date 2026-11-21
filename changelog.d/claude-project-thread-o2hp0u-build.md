- `urdr-fulltext`: reading the text of a full-text index's units takes
  about half the time: each element's name is looked up once in the skip,
  inline and choice lists instead of compared with every entry, and the
  `xml:lang` of a document's elements is looked up once per document
  instead of once per unit. Building the index over the 100 MB dictionary
  benchmark takes about 11.8 s instead of 13.8 s.
