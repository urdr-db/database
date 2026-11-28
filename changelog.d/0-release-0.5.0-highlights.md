- Highlights of 0.5.0, in plain words (the full notes are in `docs/releases/0.5.0.md`):
  queries and stylesheets use up to four cores by default and read large
  documents in parallel; `fn:distinct-values` is much faster on long lists;
  `urdr export` and Studio's Export buttons write a database out with its
  index settings, and import brings it back as it was; the server can back
  itself up on a schedule, and administrators can download a backup and
  upload it again (protocol 1.19); Studio's editor checks queries and
  stylesheets offline, explains elements from their schema, and uses TEI ODD
  customisations, as the VS Code extension does, and suggests XSLT,
  TEI and HTML names while you write a stylesheet; the TEI's `tei_all.xsd`
  loads in Studio; XSLT 3.0 passes 11,803 of
  the 11,840 W3C tests; a folder can be read as a collection; `exsl:document`
  works; queries count XML at its real size in memory and share one
  memory budget, answering "server busy" (`urdr:LIMT0005`) instead of
  running the server out of memory; a rare wrong error in full-text searches
  during writes is fixed; and the Studio desktop app is attached to the release.
