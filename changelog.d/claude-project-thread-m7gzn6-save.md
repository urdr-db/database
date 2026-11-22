- `urdr-studio`: saving a document tab checks the document's version on the
  server, so a save never overwrites changes stored or a delete made since
  the tab read it, even at the same instant (ST-08, decision
  `conditional-store`).
