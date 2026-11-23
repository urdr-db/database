# Describe schema

Taken on 23 Nov 2026.

Studio suggests element names, attributes and values in document tabs
(work package ST-11 of `docs/work-packages/studio.md`, decision ST-D13).
To suggest what a document's schema allows, it asks the server with a
new request, `DescribeSchema` (protocol 1.5), and gets the schema as an
outline: for each element name, its children, its attributes and the
values its text and attributes may take.

- **A new request, not a part of `Validate`.** Validation runs after
  each edit and its answer stays small; the outline is larger and is
  needed far less often, so it has its own request. Studio asks once a
  tab's text is first checked, again when validation names other schema
  documents, and again when the outline it has is older than 30 seconds,
  as a stored schema may change without the document's hints changing.
- **Found as `Validate` finds schemas** (decision `schema-sources`),
  through the same code: stored schemas need `read`, web copies come only
  from sites an administrator lists, and the request needs `read` on the
  document's collection. Every client gets the same checks; the outline
  says no more than reading the schema itself would.
- **XML Schema and RELAX NG in XML syntax.** RELAX NG compact syntax and
  DTDs are answered with `found` false and a note, for now.
- **Every tool** (decision `tool-parity`): the Rust client's
  `describe_schema`, `urdr shell`'s `\describe-schema` and
  `\describe-schema-file`, and the TypeScript client's `describeSchema`.
- **Nothing is kept** between requests, so an answer is always that of the
  schema as stored at the time.
- **Bounded answers.** The outline is split over frames within the
  client's frame size; an element whose children would not fit has them
  cut short, flagged as allowing others. Value lists stop at 256 values.

The others were extending `Validate` with the outline, which makes every
check larger, and reading the schema in the browser, a second copy of the
schema code (as ST-D7 turned down).
