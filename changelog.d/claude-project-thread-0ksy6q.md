- Releases: `scripts/sign-macos.sh TAG` signs and notarizes a release's macOS
  `urdr` binaries and the Urðr Studio desktop app on the maintainer's Mac,
  then uploads them with an updated `SHA256SUMS`; no Apple secrets in CI
  (`docs/releasing.md`, "Signing the macOS files").
