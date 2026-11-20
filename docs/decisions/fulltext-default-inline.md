# The default inline elements

Taken on 20 Nov 2026, for work package FT-02.

Every full-text index starts with a ready-made inline list (decision
`fulltext-inline-elements`) of TEI elements that often sit inside a word:
`hi`, `emph`, `abbr`, `expan`, `ex`, `am`, `supplied`, `unclear`, `orig`,
`reg`, `sic`, `corr`, `add`, `del`, `subst`, `restore`, `damage`, `g`, `c`
and `choice`. They match in the TEI namespace and in no namespace, which
covers TEI P5 and older TEI files without a namespace. An index can add to
the list or change it.

Elements that usually wrap whole words, such as `persName`, `term` or
`foreign`, are left off: breaking at them does no harm, and it keeps
neighbours apart. Chosen over matching the names in any namespace, where
another vocabulary's `add` or `hi` could glue two words together, and over
the TEI namespace only, which would leave older TEI files without joining.
