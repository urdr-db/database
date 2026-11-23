- `urdr-engine`: download schemas named by an `https:` location hint from the
  sites an administrator lists, once, and keep the copy for every later check;
  unlisted sites, plain `http:` and addresses inside the server's network are
  refused with `urdr:PERM0001`, downloads have size and time limits (SA-08).
- `urdr-security`: the list of schema sites and the public-address check (SA-08).
- `urdr-server`: `[schemas] hosts`, `--allow-schema-host` and
  `--max-schema-size` (SA-08).
