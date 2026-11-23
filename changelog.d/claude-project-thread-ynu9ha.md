- `urdr-xml-validate`: the Unique Particle Attribution check reads each set
  of states once, and the reader checks each distinct content model once, so
  TEI's `tei_all.xsd` compiles in about 0.4 s instead of about a minute
  (SA-01). The previous check stays as a test reference.
