- `urdr-engine`: download schemas named by an `https:` location hint from the
  sites an administrator lists, once, and keep the copy for every later check;
  unlisted sites, plain `http:` and addresses inside the server's network are
  refused with `urdr:PERM0001`, downloads have size and time limits (SA-08).
- `urdr-security`: the list of schema sites and the public-address check (SA-08).
- `urdr-server`: `[schemas] hosts`, `--allow-schema-host` and
  `--max-schema-size` (SA-08).
- `urdr-engine`: administrators add and remove schema sites while the server
  runs; the server keeps them, and the configuration's stay fixed (SA-08).
- `urdr-protocol`: protocol 1.4 adds `ManageSchemas` and `SchemaState` (frame
  types 95 and 112) to list the schema sites and downloaded copies, add and
  remove sites, and refresh or remove copies (SA-08).
- `urdr-studio`: **Admin › Schema sites** for administrators (SA-08).
