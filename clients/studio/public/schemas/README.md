# Schemas that ship with Studio

Stylesheet tabs suggest from these (`src/editor/xslComplete.ts`), read
in the browser by the schema validator (`offlineCheck.ts`, at
`file:///urdr-schemas/`). They are the same files the Urðr-XML VS Code
extension ships in `extension/schemas/` (urdr-db/vs-code-extension),
where its `schemas/README.md` and scripts say how they were made; keep
the two in step.

| File | What | Licence |
|---|---|---|
| `xslt30.rnc` | The RELAX NG schema for XSLT 3.0 stylesheets by Mohamed Zergaoui (Innovimax), as the W3C publishes it in [w3c/qtspecs](https://github.com/w3c/qtspecs) (`specifications/xslt-30/src/schema-for-xslt30.rnc`), unchanged: the `xsl:` elements, attributes and values. | BSD 3-clause, at its top |
| `tei_all.rng` | TEI's `tei_all` customisation compiled to RELAX NG with the TEI stylesheets and TEI P5 4.12.0 in `../tei-stylesheets`: for stylesheets that write TEI. | © the TEI Consortium, BSD 2-clause or CC BY 3.0 |
| `html5/` | The XHTML schema of the [Nu Html Checker](https://github.com/validator/validator) (`schema/html5`), with its own datatypes (`http://whattf.org/datatype-draft`) read as plain strings, since the schema outline knows only the XSD and RELAX NG ones: for stylesheets that write HTML, in the XHTML namespace or in none. | MIT, in `html5/LICENSE` |
