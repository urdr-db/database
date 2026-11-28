- `urdr-xml-validate`: an XSD whose documents import each other, such as the
  TEI's `tei_all.xsd`, now loads in the browser and the VS Code extension,
  whose resolvers parse a document again each time it is named. A document
  named twice is recognised by its base URI, instead of the cycle being
  followed until "includes and imports nested more than 64 documents deep"
  (SCHM0001).
