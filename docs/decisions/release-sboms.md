# SBOMs on every release, actions pinned to commits

Taken on 29 Nov 2026 by Martin, as step 2 of meeting the EU Cyber
Resilience Act's rules voluntarily (decision `security-policy`; Annex I
part II, items 1 and 7).

- **SBOMs.** A software bill of materials lists every component a program
  is built from, with versions and licences, so a user can check whether a
  newly announced flaw in some library affects them. The release workflow's
  `sbom` job writes three in CycloneDX 1.5 JSON and puts them on the
  release, in `SHA256SUMS` too: `urdr-VERSION.cdx.json` (the server, from
  `cargo cyclonedx` over every target platform, build-only crates left out),
  `urdr-client-VERSION.cdx.json` and `urdr-studio-VERSION.cdx.json` (from
  `@cyclonedx/cyclonedx-npm`, development packages left out). Both tools are
  pinned to one version. The Docker image is the server and Studio on a
  distroless base, so those two describe it.
- **Actions pinned to commits.** Workflows name every action from another
  repository by its full commit hash, with the version in a comment, so a
  moved or hijacked tag cannot change what runs in jobs that hold secrets
  or write access (finding L6 of the security reviews). Dependabot keeps
  them current. `dtolnay/rust-toolchain` keeps its version name, which
  `scripts/rust-toolchain.py` checks against `rust-toolchain.toml`
  (decision `rust-toolchain-pin`); pinning it too means changing that
  script, and is left for later.

Not yet: signed checksums or build attestations, and SBOMs for the desktop
app. GitHub's artifact attestations need a public repository on this plan.
