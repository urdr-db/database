# Where DTD validation runs

Taken on 23 Nov 2026.

DTD validation checks a document tree after parsing, in module `dtd` of
`urdr-xml-validate`, as RELAX NG and Schematron do. The parser
(`urdr-xml-parse`) does not validate. It keeps every declaration of the
DTD as a `doctype::DocumentType`, given by `Parser::document_type` and
`parse_document`. It also notes the few validity problems that a tree
cannot show, because the tree no longer has CDATA sections, references,
entity boundaries or parameter-entity boundaries:

- a CDATA section, an entity reference or a character reference where the
  DTD allows none, such as in an element declared `EMPTY`;
- a declaration or group that starts and ends in different
  parameter-entity replacement texts;
- a reference to an undeclared entity in a document whose DTD was read in
  full;
- a standalone document that relies on an external declaration for an
  attribute's default or for normalizing its value.

The validator reports these notes along with its own errors (package
SA-10 of `docs/work-packages/schema.md`).

The alternative was to validate inside the parser, with an option that
reports errors as the document is read. That makes the parse-only rules
simpler, but it only works on documents as they are parsed: a query could
not check a stored document against a DTD, and the parser (layer 2) would
carry a second job.
