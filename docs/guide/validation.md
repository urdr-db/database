# Checking documents against a schema

A **schema** is a rulebook for a kind of document: which elements may
appear, in what order, and what their values look like (a date, a whole
number). **Validating** a document means checking it against that
rulebook. It catches mistakes a well-formedness check cannot, like a
`<letter>` without its `date`, or `n="twelve"` where a number belongs.

Urdr checks documents against **XML Schema (XSD 1.1)** on the server.
RELAX NG, Schematron and DTDs are still being built. Nothing is stored
when you check: you can check a draft before you save it.

## Which schema is used

You can name the schema yourself. Otherwise Urdr uses the one the
document points to, the way an XML editor would: an
`xsi:noNamespaceSchemaLocation` or `xsi:schemaLocation` attribute, or an
`xml-model` processing instruction. Paths work like links between web
pages. In `/archive/letters/1752.xml`, `../schemas/letters.xsd` means
`/archive/schemas/letters.xsd`, and `/other/schemas/x.xsd` names a schema
in another database. Schemas must be stored in Urdr. One on the web is
not fetched yet, and then the answer says "not checked" and why.

Checking needs `read` on the document's collection and on each schema.

## From the shell

```text
urdr> \validate archive letters/1752.xml
invalid: 1 problem
  /letters[1]/letter[2]/@n: 'twelve' is not a valid xs:integer [cvc-datatype-valid.1.2.1]
schemas: /archive/schemas/letters.xsd
urdr> \validate-file draft.xml archive letters/1753.xml
valid
schemas: /archive/schemas/letters.xsd
```

`\validate DB PATH [SCHEMA]` checks a stored document.
`\validate-file FILE DB PATH [SCHEMA]` checks a file on your computer as
if it were stored at PATH, so its schema hints resolve from there. Each
problem is shown with its place in the document. In
`/letters[1]/letter[2]/@n`, `[2]` means "the second `letter`", and the
constraint in square brackets names the XSD rule that was broken.

## Over HTTP

```sh
curl -u admin -H 'Content-Type: application/json' https://localhost:7878/v1/validate \
  -d '{"database": "archive", "path": "letters/1752.xml"}'
```

Add `"text"` to check a draft instead of the stored document, and
`"schema"` to name the schema. The answer is a JSON report:
`{"status": "invalid", "schemas": [...], "issues": [{"constraint": ...,
"path": ..., "message": ...}], "note": ""}`, where `status` is `valid`,
`invalid` or `no-schema` (then `note` says why nothing was checked).
See [`docs/http-api.md`](../http-api.md#validation).

## From the clients and Studio

The TypeScript client's `validate` and the Rust client's `validate` send
a text the same way. Studio's XML editor checks as you type and lists
problems under Problems ([Using Studio](studio.md)).

## Not yet

- RELAX NG, Schematron and DTD validation.
- Schemas on the web, and the `validate { }` expression in queries.
- Checking documents automatically when they are stored.
