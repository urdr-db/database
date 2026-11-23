# Urdr's own functions

XQuery comes with a large standard library of functions: `count`,
`string-join`, `format-date`, `parse-json` and some two hundred more.
They behave in Urdr as the W3C describes them in
[XPath and XQuery Functions and Operators 3.1](https://www.w3.org/TR/xpath-functions-31/).

Urdr adds a few functions of its own, for things the standard does not
cover: searching text, checking documents against RELAX NG and
Schematron, and deleting or moving stored documents. Each group has its
own **namespace**, a name that keeps it apart from the standard
functions, much like a surname keeps two people called Ada apart. The
prefixes below are already declared in every query, so you can write
`ft:search(...)` without a `declare namespace` line.

| Prefix | Namespace | For |
| --- | --- | --- |
| `ft` | `urn:urdr:ft` | Full-text search |
| `validate` | `urn:urdr:validate` | RELAX NG and Schematron checks |
| `urdr` | `urn:urdr` | Deleting and renaming documents in update queries |

## Full-text search (`ft:`)

How searching works, and how to set up an index for it:
[Full-text search](full-text.md).

| Function | What it gives |
| --- | --- |
| `ft:search($nodes, $query)` | The nodes among `$nodes` that match the search `$query`, best match first. |
| `ft:search($nodes, $query, map { 'limit': 20 })` | The same, only the best 20. |
| `ft:score($node)` | How well the node matched the last search that found it, as a number; `0` if none did. |
| `ft:snippet($node, $query)` | A `<snippet>` element with about 160 bytes of the node's text around the first match, each matching word in `<mark>`. |
| `ft:snippet($node, $query, map { 'width': 300 })` | The same, about 300 bytes. |

```xquery
for $hit in ft:search(collection('library')//blurb, 'whale OR love', map { 'limit': 10 })
return <hit score="{ ft:score($hit) }">{ ft:snippet($hit, 'whale OR love') }</hit>
```

A search text that is not valid, such as a `"` without its partner,
answers `urdr:FTQY0001`.

## Schema checks (`validate:`)

What each schema language is for, and examples:
[Checking documents against a schema](validation.md#relax-ng-and-schematron-in-queries).

| Function | What it gives |
| --- | --- |
| `validate:rng($doc, $schema)` | `true` if `$doc` is valid against the RELAX NG schema, else `false`. |
| `validate:rng($doc, $schema, map { 'syntax': 'compact' })` | The same, with `$schema` a string in RELAX NG compact syntax. |
| `validate:rng-report($doc, $schema)` | A `validate:report` element listing every problem with its path. Takes the same options. |
| `validate:schematron($doc, $schema)` | `true` if no Schematron rule fails, else `false`. Warnings and notes do not count. |
| `validate:schematron($doc, $schema, map { 'phase': 'ID' })` | The same, for one phase of the schema. |
| `validate:schematron-report($doc, $schema)` | The SVRL report, Schematron's standard report. Takes the same options. |

## Deleting and moving documents (`urdr:`)

These change the database, so they may only be used in an update query,
like `insert node` or `fn:put`:
[Changing documents](updates.md).

| Function | What it does |
| --- | --- |
| `urdr:delete-document($uri)` | Deletes the stored document at `$uri`, such as `'/library/books/old.xml'`. |
| `urdr:rename-document($from, $to)` | Moves a document to another name or collection of the same database. It keeps its indexes. |

The standard `fn:put($node, $uri)` stores a new document, or replaces
one. One query may do only one of these three things to each document,
or it fails with `urdr:UPD0001`.

## See also

- [Error codes](errors.md), for what each error means.
- [`docs/query/full-text.md`](../query/full-text.md) and
  [`docs/query/validation.md`](../query/validation.md), the exact
  signatures and types.
