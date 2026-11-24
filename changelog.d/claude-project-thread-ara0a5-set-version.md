- `xtask`: `cargo xtask set-version <VERSION | patch | minor | major>` sets the
  release version in `Cargo.toml`, `Cargo.lock`, both `package.json` and
  `package-lock.json` files and the TypeScript client's `CLIENT_VERSION`. The
  Release workflow gains a `bump` choice (and takes a new `version`) that sets
  the version and folds the changelog before testing, then moves `main` to that
  commit when it publishes, so a release can be started at any time in one run.
- `scripts`: the test-suite fetch scripts that download only some files
  (RELAX NG, Schematron, XSLT 3.0, XQUTS, XQFTTS) fetch those files' contents
  before checking them out, so git 2.56 on the Windows runners no longer fails
  with "unable to read sha1 file".
