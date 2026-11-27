- `urdr-xslt`: a compiled stylesheet keeps the values of its static
  variables and parameters in the form that crosses threads
  (`Stylesheet::statics` is a `static_eval::KeptStatics`), and each run
  reads them as values of its own thread (decision `values-per-thread`,
  step 3; follows P1-05). The messages of a transformation wait in that
  form too, and a source read again with other whitespace rules is kept
  as its tree. Results do not change.
- `urdr-engine`: the documents a query reads from files or reads late,
  the nodes its index scans and full-text searches found, and the items
  of a result that wait for the caller are kept in the form that crosses
  threads.
- `urdr-qt3-runner`: the documents and collections of a test
  environment are kept in the form that crosses threads
  (`Available::documents`, `Available::collections`).
