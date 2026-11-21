- `urdr-protocol`: protocol 1.1 adds `Validate` and `ValidationReport`, which
  check a text against its XML Schema without storing it, and the error
  code `urdr:SCHM0001` (ST-08, decision `validate-request`).
- `urdr-engine`: `Session::validate` finds the schema a text names through
  its location hints or `xml-model` instruction among stored documents and
  reports each issue with its constraint and node path (ST-08).
- `urdr-xml-validate`: validation error paths give each step's position
  among same-named siblings, such as `/letters[1]/letter[2]/@n` (ST-08).
- `urdr-server`: answers `Validate`, with the text in pieces like
  `StoreDocument` (ST-08).
- `urdr-client`: `Client::validate`, sent only to servers that speak 1.1
  (ST-08).
- `@urdr/client`: `Client.validate`, sent only to servers that speak 1.1
  (ST-08).
- `urdr-studio`: the XML editor checks a well-formed document against the
  schema it names and lists schema errors in Problems at their line; the
  state reads Valid when there are none (ST-08).
