- `urdr-xq-plan`: `declare default collation` is for the module it is written in (XQuery 3.1,
  section 4.4). A library module's declaration was ignored: its functions and variables
  compared with the importing query's default collation, and `default-collation()` in them
  gave that one. A library without a declaration no longer takes the importing query's, and a
  module can declare the codepoint collation over a default the host gives. An inline
  function written inside the `urdr:default-collation` pragma keeps that collation wherever
  it is called (X-05).
