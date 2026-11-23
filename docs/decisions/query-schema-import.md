# Schema import in server queries

Taken on 23 Nov 2026, from the maintainer's answers on four decision
cards (audit item 1, package SA-08).

- **Finding the schema.** `import schema` in a query the server runs
  finds its schema by the `at` locations only: a stored schema
  (`/database/collection/name.xsd`, or a path relative to the query's
  context document) or an address on a listed schema site. Without a
  location the query fails with `XQST0059`. Registration by namespace
  may come later on top. Rejected: searching the database for any
  schema with the target namespace (slow, and ambiguous with two
  versions).
- **Permissions.** The same rules as validation (decision
  `schema-sources`): `read` on every stored schema document, web schemas
  only from listed sites, and any user who runs a query may cause the
  first download, within the store's limits. Rejected: queries using
  only copies already kept.
- **Plain http.** A query never agrees to plain `http:` itself. It uses
  a copy the server keeps because someone agreed while validating;
  otherwise it fails with `XQST0059`, saying so. Rejected: an agreement
  flag on the query request (a protocol change), and refusing kept
  copies in queries.
- **Cache.** One server-wide cache of compiled schemas, keyed by the
  content of every schema document read. Before each use the documents
  are read again as the caller may read them and compared, so edits take
  effect at once and permissions still hold. It serves queries first,
  then the Validate request for XSD and RELAX NG. Rejected: no cache
  (every compile adds to the process-wide list of schema types, decision
  `user-type-values`), and a cache for queries only.
