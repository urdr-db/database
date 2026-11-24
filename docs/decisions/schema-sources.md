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

## Plain http after the user agrees

Added on 23 Nov 2026, from the maintainer's answers on two decision
cards. Most TEI documents name their schema as
`http://www.tei-c.org/...`, which the https-only rule refused. Plain
`http:` is now allowed, on listed sites only, when the user who asks has
agreed after being told the dangers: anyone on the way can read and
change such a download, a changed schema can let bad documents pass or
good ones fail, and its Schematron rules run on the user's documents.
Clients ask once per project (Studio keeps the answer in the project;
the shell has `\http-schemas` and `--allow-http-schemas`). Requests say
so with `allow_http` (protocol 1.8); without it, a plain `http:` schema
the server has no copy of is not downloaded, and the report lists it in
`http_schemas` so the client can ask.

The address checks, the size and time limits and the refusal of
internal addresses are the same as for `https:`. The copy is kept like
any other and, by the maintainer's choice, used by everyone once
downloaded, agreed or not; copies downloaded over plain http are marked
(`SchemaCopy.plain_http`, shown in Studio's Settings › Schema sites) so an
administrator can see and refresh them.

Upgrading `http:` hints to `https:` on the same host, and an
administrator's per-site switch, were the alternatives; the maintainer
chose the user's explicit agreement. Keeping plain copies for the users
who agreed only was also offered, and declined for simplicity.
