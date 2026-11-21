# Schema sources

Taken on 21 Nov 2026.

Validators and queries find schemas of every language in two places
(package SA-08 of `docs/work-packages/schema.md`):

- **Stored in a database**, registered by target namespace or name. A
  relative location hint, such as `xsi:noNamespaceSchemaLocation="haller.xsd"`,
  resolves against the document's URI inside the database.
- **Fetched from the web**, over HTTPS only, from sites an administrator
  lists: `[schemas] hosts` in `urdr.toml` or `--allow-schema-host`, with
  the same patterns as `[sandbox] hosts` (`tei-c.org`, `*.example.org`).
  The list is empty by default. A fetched schema is kept in the database
  and reused until an administrator refreshes it, so validation does not
  depend on the site being up and results do not change behind the
  user's back. Fetches have size and time limits and never go to
  addresses inside the server's own network. A hint naming an unlisted
  site fails with `urdr:PERM0001`.

Location hints are read from `xsi:schemaLocation`,
`xsi:noNamespaceSchemaLocation`, `xml-model` processing instructions and
DOCTYPE system identifiers. Nothing is ever read from the server's own
file system.

The list is separate from the query sandbox's `hosts` and needs no
`network` grant: fetching a schema only downloads it once, so users can
validate against TEI without being given general network access. This
keeps invariant 15 (nothing leaves the database unless an administrator
opens it).

The alternatives were any HTTPS site for roles with a network grant, and
any site for everyone, which would have needed invariant 15 changed.
