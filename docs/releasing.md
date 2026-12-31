# Releasing

`.github/workflows/release.yml` tests and packages a release (P1-26, decision 73). It runs on macOS and Windows as well as Linux, so it runs only for a pushed `v*` tag or when started by hand.

## What a release contains

| Artifact | Built on | Notes |
| --- | --- | --- |
| `urdr-VERSION-x86_64-unknown-linux-musl.tar.gz` | Linux | Fully static (musl); runs on any x86-64 Linux |
| `urdr-VERSION-aarch64-apple-darwin.tar.gz` | macOS | Apple silicon, macOS 11 or later |
| `urdr-VERSION-x86_64-pc-windows-msvc.zip` | Windows | C runtime linked in; no redistributable needed |
| `urdr-client-VERSION.tgz` | Linux | The npm package of the TypeScript client, as `npm pack` makes it |
| `urdr-VERSION.cdx.json`, `urdr-client-VERSION.cdx.json`, `urdr-studio-VERSION.cdx.json` | Linux | Software bills of materials (SBOMs) in CycloneDX 1.5 JSON: every component, with its version and licence, of the server (all platforms), the npm package and Studio (decision `release-sboms`). The Docker image holds the server and Studio, so those two describe it too, apart from its distroless base |
| `SHA256SUMS` | | Checksums of the files above |
| `ghcr.io/urdr-db/urdr:VERSION` | Linux | Docker image of the Linux binary and Studio (see "Docker" in `docs/server.md`) |
| `ghcr.io/urdr-db/urdr:VERSION-headless` | Linux | The same image without Studio: only the server |

Each archive holds `urdr` (or `urdr.exe`), `LICENSE` and `README.md`. macOS has no fully static binaries; the macOS build links only the system libraries every Mac has.

Before anything is published, both Docker images must pass the slice 1 scenario (`tests/slice1`, run with `URDR_DOCKER_IMAGE`), the npm package must pass its tests and `npm publish --dry-run`, and `cargo test --workspace` must pass on all three platforms. Trivy must find no serious weakness with a fix in the images either ("When the image scan stops a release" below).

## Dry run

Start **Release** by hand from the Actions tab with **publish** left unticked. The parts that are ticked are built and tested, and the archives, the npm package and the image (`docker-image`, a `docker save` file) are kept as workflow artifacts for 90 days. Nothing is released or pushed. The version is the crate version with `-dev.` and the commit, such as `0.1.0-dev.1a2b3c4`.

## Making a release

### Long runs first

The long test, benchmark and security advisory runs no longer run on a schedule (`docs/ci.md`). Before each release, check the repository's Security tab for open Dependabot alerts, then start them by hand on `main` from the Actions tab, or with `gh workflow run`, and check that they pass and that the numbers have not slipped:

| Workflow | What to check |
|---|---|
| **Security** (`security.yml`) | `cargo deny check advisories` and `npm audit` pass |
| **Nightly** (`nightly.yml`) | Fuzzing found no crash; the coverage point went to the chart |
| **Nightly simulation** (`simulation.yml`) | All crash simulations pass |
| **Benchmarks** (`bench.yml`), once with **dictionary_size** `100MB` and once with `1GB` | No benchmark is more than 5% slower than at the last release on the same kind of machine (`docs/testing/benchmarks.md`) |
| **Comparison** (`compare.yml`) | The databases agree; speed and size against BaseX and eXist-db are as expected |

```sh
gh workflow run security.yml --ref main
gh workflow run nightly.yml --ref main
gh workflow run simulation.yml --ref main
gh workflow run bench.yml --ref main -f dictionary_size=100MB
gh workflow run bench.yml --ref main -f dictionary_size=1GB
gh workflow run compare.yml --ref main
```

They take a few hours together. A failure blocks the release until it is fixed or understood.

### Notes and version

First write the release's notes in plain words in `docs/releases/VERSION.md` (see `docs/releases/0.5.0.md`) and merge them. When the release fixes a security flaw that reached an earlier release, the notes get a **Security** heading that names each advisory, its severity and the versions it affects, and the advisory is published on the repository's Security tab when the release is (decision `security-policy`, see `SECURITY.md`). The draft release starts with that file's text, followed by the list of downloads.

The quickest way is one run from the Actions tab that also sets the version:

1. Open **Release**, choose **Run workflow** on `main`, tick the parts to release (see the table below), tick **publish**, and choose **bump**: `patch` (0.3.1 to 0.3.2), `minor` (0.3.1 to 0.4.0) or `major` (0.3.1 to 1.0.0). For a pre-release or any other exact version, leave **bump** at `none` and type it in **version** instead, such as `0.4.0-alpha.1`.

   The workflow then runs `cargo xtask set-version` and `cargo xtask changelog-release` on the latest `main`, commits the result as `Release VERSION` on a temporary `release/vVERSION` branch, and tests and builds that commit. Only when everything has passed does it bring that commit into `main`, create the tag `vVERSION` on it and publish. When `main` has not moved, it is fast-forwarded to the release commit; when pull requests were merged during the run, the release commit is merged into `main` instead, and the tag stays on the tested release commit. Only a merge conflict, such as another change to the version, stops the release, before anything is published: run it again then. A failed run, or a dry run, leaves `main` and the tags as they were, and the branch is deleted at the end either way. Updating `main` needs the workflow's `GITHUB_TOKEN` to be allowed to push to `main`; if a branch rule blocks it, use the steps below instead.

Or set the version yourself first:

1. Run `cargo xtask set-version VERSION` (or `patch`, `minor` or `major`). It sets the version in `Cargo.toml` (`[workspace.package] version`) and the workspace's crates in `Cargo.lock`, `clients/typescript/package.json`, its `package-lock.json` and `CLIENT_VERSION` in `clients/typescript/src/client.ts` (which the client reports to the server). Studio has its own versions in urdr-db/studio. Then run `cargo xtask changelog-release VERSION`. Merge that.
2. Start the release, either way:
   - **From the Actions tab:** open **Release**, choose **Run workflow** on `main`, tick the parts to release, tick **publish**, leave **bump** at `none` and set **version** to `0.1.0`. The parts are:

     | Part | What it makes |
     | --- | --- |
     | **docker** (ticked by default) | The Docker image, with the Urðr Studio release named in `studio.lock` inside, pushed to GHCR. Enough for `docker compose up` |
     | **studio** | `urdr-studio-VERSION.zip`, for running Studio from `urdr serve --studio DIR` without Docker, and `urdr-studio-app-VERSION.zip`, the offline app |
     | **binaries** | The four `urdr` archives. Also runs the tests on macOS and Windows, which cost more runner minutes. A macOS or Windows failure does not stop the release (see "When macOS or Windows fails") |
     | **npm** | `urdr-client-VERSION.tgz`, which goes to npm when the release is published |

     The workflow tests and builds the latest `main`, and only when everything has passed does it create the tag `v0.1.0` on that commit and publish: the image to GHCR, and the other parts as a draft GitHub release. A failed run leaves no tag, so it can simply be run again. Each version is released once, so tick every part that version needs.
   - **By pushing a tag:** `git tag v0.1.0 && git push origin v0.1.0` on the merge commit.

   Either way the workflow refuses a version that does not match both files, and a tag that already exists.
3. When the workflow is green, the image is on GHCR and a draft release with the archives is on the Releases page. A version with a hyphen (`0.1.0-alpha.1`) is marked as a pre-release and does not move the image's `latest` or `headless` tags.
4. Wait for the **Desktop app** run of the tag to attach the desktop installers (about half an hour), then check the draft and publish it.
5. Publishing the release starts **Publish npm package** (`publish-npm.yml`), which puts the release's `urdr-client-VERSION.tgz` on npm, so npm gets exactly the tested file (decision `npm-trusted-publishing`). A version with a hyphen goes to the `alpha` tag instead of `latest`. A release without that file is skipped. Check that the run is green. It needs the one-time setup under "Publishing to npm" below.

## Publishing to npm

npm lets the workflow in by name ("trusted publishing"), so no npm password or token is stored on GitHub. To set it up, on the day of a release and before publishing it, since npm drops a setup that has published nothing within 2 days:

1. Sign in to npmjs.com, open `@urdr/client`, then **Settings**.
2. Under **Trusted Publisher**, choose **GitHub Actions** and fill in: organization `urdr-db`, repository `database`, workflow filename `publish-npm.yml`, environment empty. Under the allowed actions, allow `npm publish`; npm does not allow it by default.
3. Save, then publish the release on GitHub.
4. Once that has worked, set **Publishing access** to **Require two-factor authentication and disallow tokens**.

npm checks these values only when something is published. If the run fails because npm refuses it, compare them with the list above (a saved setup cannot be edited: delete it and add a new one), then re-run the failed job from the Actions tab.

Things that would break it: renaming `publish-npm.yml`, moving the repository without changing `repository` in `clients/typescript/package.json` (npm compares the two), or publishing the release with a workflow's own `GITHUB_TOKEN`, which starts no other workflow.

If the workflow cannot publish, do it by hand from the downloaded file:

```sh
npm login
npm publish urdr-client-0.1.0.tgz              # a release
npm publish urdr-client-0.1.0-alpha.1.tgz --tag alpha   # a pre-release
```

`package.json` sets public access, so scoped publishing needs no `--access` flag.

## Image-only release

To publish only the Docker image, after setting the version run **Release** from the Actions tab with only **docker** ticked, or push an `image-v` tag instead of a `v` tag: `git tag image-v0.1.0 && git push origin image-v0.1.0`. The workflow then runs the Linux tests, builds only the Linux binary, tests the image with the slice 1 scenario and pushes it to GHCR as `VERSION` and `VERSION-headless` (and `latest` and `headless`, unless the version has a hyphen). It uses no macOS or Windows runners and makes no GitHub release, so there are no archives, npm package or Studio zip to publish. The version must still match `Cargo.toml` and `package.json`. A later full release of the same version can be made by pushing `vVERSION` on the same commit; it pushes the same image tag again.

The first GHCR push creates a private package. To let anyone pull the image, set its visibility to public once under the package's settings on GitHub.

## When the image scan stops a release

The **Image scan** job compares both Docker images with public lists of known weaknesses (decision `image-scan`). It stops the release for a weakness rated high or critical that has a fix; its summary on the run's page names the package and the fixed version. What to do depends on where the package is:

1. **In the base image** (a Debian package such as `tzdata`): run the release again. The build takes the newest base each time. If the base has no update yet, look whether a newer one exists, as when `static-debian12` was replaced by `static-debian13`.
2. **In a Rust crate:** update it with `cargo update -p CRATE`, merge that, and run the release again.
3. **If it does not affect Urðr**, or there is no other way: add it to `.trivyignore.yaml` with the reason and an end date, and merge that.

If Trivy could not download its list, run the failed job again. To scan on your own machine: `python3 scripts/scan-image.py IMAGE`.

## When macOS or Windows fails

macOS and Windows are tested and built by `.github/workflows/release-macos.yml` and `.github/workflows/release-windows.yml`, which **Release** calls when the binaries are ticked. If the tests or the build fail on one of them, the release still goes ahead with everything else (decision `release-windows-later`): the Linux archive, the other platform, the image, the npm package and the Studio zips. That platform's binaries are left out, since their tests did not pass. The draft release then says **macOS binaries pending** or **Windows binary pending**, and the run shows as failed so it is not missed.

To add them later, once the cause is fixed:

1. Open **Release (macOS)** or **Release (Windows)** in the Actions tab, choose **Run workflow**, and give the release's tag, such as `v0.4.0`.
2. If the tag itself cannot pass on that platform (the fix is in the code), also give **ref**: a branch or commit with the fix. It must carry the same version as the tag, so normally a commit on `main` before the next version bump. The binaries then include that commit's other changes too; say so in the release notes.
3. The run tests that commit, builds `urdr-VERSION-aarch64-apple-darwin.tar.gz` (macOS, Apple silicon only) or `urdr-VERSION-x86_64-pc-windows-msvc.zip` (Windows), adds them to the release only if the tests passed, and updates `SHA256SUMS`. Then remove the "pending" line from the release notes.

The release can be published before or after this; the binaries are added either way.

To only run the macOS tests, for example on a branch before a release, start **Release (macOS)** with no tag, on that branch or with **ref**. Nothing is built or released then.

## Rebuilding a release without a new version

While the project has no users to tell, a fix can go into an existing release instead of a new version. Merge the fix to `main` before the next version bump (main must still carry the release's version), then:

1. Open **Release** in the Actions tab and choose **Run workflow** on `main`.
2. Give **rebuild** the release's tag, such as `v0.5.0`, and tick the parts to rebuild. Leave **bump** at `none` and **version** empty; **publish** is ignored.
3. The run tests and builds `main` as for a release. When everything has passed it moves the tag to that commit, replaces the rebuilt files on the GitHub release (draft or published) and their lines in `SHA256SUMS`, and pushes the image again under the same tags. It makes no bump, changelog entry or release notes; files that were not rebuilt stay.
4. Rebuild macOS or Windows binaries that failed with **Release (macOS)** or **Release (Windows)** as above.

What a rebuild cannot change:

- **npm** never accepts the same version twice. If `urdr-client-VERSION.tgz` was already published, the rebuilt file is only on the GitHub release; npm keeps the old one.
- **Docker** tags are overwritten. Anyone who pulled `VERSION` before has the old image under the same name until they pull again.
- **Installed copies** of the desktop app and `urdr` see the same version number, so nothing tells them they changed: install again by hand.

## Windows build speed

Windows jobs use `.github/actions/windows-build`, which leaves the workspace, the Cargo and rustup folders and the runner's temporary folder out of Microsoft Defender's real-time scans and links with `rust-lld` instead of MSVC's `link.exe`. The runners are discarded after each job, so the scan exclusions do not outlive it. The desktop app's installer keeps `link.exe` (input `lld: "false"`), which its Windows resources are tested with.

## Signing the macOS files

A Mac warns about, or refuses to open, programs from the internet unless Apple knows who made them. Two things make it trust them:

- **Signing** stamps the file with your Developer ID certificate, like a wax seal: it says who made it and shows that nobody changed it since.
- **Notarizing** sends the signed file to Apple, which scans it for malware and records a "ticket" for it. **Stapling** glues that ticket onto an app or `.dmg`, so the Mac can check it even offline. A bare program like `urdr` cannot hold a ticket; the Mac looks it up online instead.

The release workflow does neither, and CI holds no Apple secrets. Instead, sign on your own Mac after the release is made, while it is still a draft, with `scripts/sign-macos.sh`. It signs:

| File | Where it comes from | What the script does |
| --- | --- | --- |
| `urdr-VERSION-aarch64-apple-darwin.tar.gz` | The release | Signs the `urdr` binary inside, notarizes it, packs it again under the same name |

Then it updates `SHA256SUMS` and uploads the files to the release with `gh release upload --clobber`, replacing the unsigned archives. Urðr Studio's desktop app is released and signed from urdr-db/studio ([docs/desktop.md](https://github.com/urdr-db/studio/blob/main/docs/desktop.md)).

### One-time setup

1. **Certificate.** Join the Apple Developer Program, then in Xcode open **Settings › Accounts › Manage Certificates** and add a **Developer ID Application** certificate (or make one at developer.apple.com and double-click the downloaded file). Check it is there:

   ```sh
   security find-identity -v -p codesigning   # lists "Developer ID Application: Your Name (TEAMID)"
   ```

2. **Notarization login.** Store it once in the keychain under the profile name `urdr-notary`, in one of two ways:

   ```sh
   # With your Apple ID and an app-specific password
   # (account.apple.com › Sign-In and Security › App-Specific Passwords):
   xcrun notarytool store-credentials urdr-notary \
     --apple-id you@example.org --team-id TEAMID --password abcd-efgh-ijkl-mnop

   # Or with an App Store Connect API key
   # (appstoreconnect.apple.com › Users and Access › Integrations › Team Keys,
   # role Developer; download the .p8 file once):
   xcrun notarytool store-credentials urdr-notary \
     --key ~/AuthKey_KEYID.p8 --key-id KEYID --issuer ISSUER-UUID
   ```

   The app-specific password is simplest. The API key does not depend on your Apple ID password or two-factor login, and can be revoked on its own.

3. **Tools.** Xcode's command line tools (`xcode-select --install`) and the GitHub CLI, logged in (`brew install gh && gh auth login`).

### Each release

1. Make the release as above, with **binaries** ticked, and leave it as a draft.
2. From a checkout of the repository on your Mac:

   ```sh
   scripts/sign-macos.sh v0.4.0
   ```

   It checks the certificate, the notarization login and the release first, and stops with a clear message at the first step that fails. If Apple rejects a file, it prints Apple's log. Notarization usually takes a few minutes per submission. The signed files are kept in `./signed-v0.4.0`.
3. Publish the draft.

Options: `--identity NAME` picks a certificate when there are several (the default is the first Developer ID Application one), `--profile NAME` another keychain profile, `--studio FILE` signs a local `urdr-studio-VERSION-macos.app.tar.gz` instead of downloading the artifact, `--no-server` or `--no-studio` signs only one of them, and `--no-upload` leaves the release alone. `scripts/sign-macos.sh --help` lists them all.

To check a signed file on any Mac:

```sh
codesign --verify --strict --verbose=2 urdr                  # the signature
spctl --assess --type open --context context:primary-signature -v urdr-studio-0.4.0-macos.dmg   # Gatekeeper accepts it
xcrun stapler validate urdr-studio-0.4.0-macos.dmg           # the ticket is stapled
```

Neither part needs extra entitlements (special permissions written into the signature): `urdr` is a plain program, and the desktop app's web view runs its JavaScript in Apple's own processes, which have their own.
