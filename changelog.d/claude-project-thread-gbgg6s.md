- `ci`: publishing a GitHub release publishes its `urdr-client-VERSION.tgz` to npm, with npm's trusted
  publishing and no stored token (decision `npm-trusted-publishing`).
- `clients/typescript`: the npm package names `urdr-db/database` as its repository, as npm requires for
  trusted publishing.
