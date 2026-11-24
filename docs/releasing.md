# Releasing

`.github/workflows/release.yml` tests and packages a release (P1-26, decision 73). It runs on macOS and Windows as well as Linux, so it runs only for a pushed `v*` tag or when started by hand.

## What a release contains

| Artifact | Built on | Notes |
| --- | --- | --- |
| `urdr-VERSION-x86_64-unknown-linux-musl.tar.gz` | Linux | Fully static (musl); runs on any x86-64 Linux |
| `urdr-VERSION-aarch64-apple-darwin.tar.gz` | macOS | Apple silicon, macOS 11 or later |
| `urdr-VERSION-x86_64-apple-darwin.tar.gz` | macOS | Intel, macOS 11 or later; cross-built, so not run in CI |
| `urdr-VERSION-x86_64-pc-windows-msvc.zip` | Windows | C runtime linked in; no redistributable needed |
| `urdr-client-VERSION.tgz` | Linux | The npm package of the TypeScript client, as `npm pack` makes it |
| `urdr-studio-VERSION.zip` | Linux | The built Urðr Studio, for `urdr serve --studio DIR` (`docs/studio/running.md`) |
| `urdr-studio-app-VERSION.zip` | Linux | The offline Urðr Studio, which runs without a server; put it on any HTTPS site (`docs/studio/running.md`, "The offline app") |
| `SHA256SUMS` | | Checksums of the files above |
| `ghcr.io/silencesys/urdr:VERSION` | Linux | Docker image of the Linux binary and Studio (see "Docker" in `docs/server.md`) |

Each archive holds `urdr` (or `urdr.exe`), `LICENSE` and `README.md`. macOS has no fully static binaries; the macOS build links only the system libraries every Mac has.

Before anything is published, the Docker image must pass the slice 1 scenario (`tests/slice1`, run with `URDR_DOCKER_IMAGE`), the npm package must pass its tests and `npm publish --dry-run`, and `cargo test --workspace` must pass on all three platforms.

## Dry run

Start **Release** by hand from the Actions tab with **publish** left unticked. The parts that are ticked are built and tested, and the archives, the npm package and the image (`docker-image`, a `docker save` file) are kept as workflow artifacts for 90 days. Nothing is released or pushed. The version is the crate version with `-dev.` and the commit, such as `0.1.0-dev.1a2b3c4`.

## Making a release

The quickest way is one run from the Actions tab that also sets the version:

1. Open **Release**, choose **Run workflow** on `main`, tick the parts to release (see the table below), tick **publish**, and choose **bump**: `patch` (0.3.1 to 0.3.2), `minor` (0.3.1 to 0.4.0) or `major` (0.3.1 to 1.0.0). For a pre-release or any other exact version, leave **bump** at `none` and type it in **version** instead, such as `0.4.0-alpha.1`.

   The workflow then runs `cargo xtask set-version` and `cargo xtask changelog-release` on the latest `main`, commits the result as `Release VERSION` on a temporary `release/vVERSION` branch, and tests and builds that commit. Only when everything has passed does it bring that commit into `main`, create the tag `vVERSION` on it and publish. When `main` has not moved, it is fast-forwarded to the release commit; when pull requests were merged during the run, the release commit is merged into `main` instead, and the tag stays on the tested release commit. Only a merge conflict, such as another change to the version, stops the release, before anything is published: run it again then. A failed run, or a dry run, leaves `main` and the tags as they were, and the branch is deleted at the end either way. Updating `main` needs the workflow's `GITHUB_TOKEN` to be allowed to push to `main`; if a branch rule blocks it, use the steps below instead.

Or set the version yourself first:

1. Run `cargo xtask set-version VERSION` (or `patch`, `minor` or `major`). It sets the version in `Cargo.toml` (`[workspace.package] version`) and the workspace's crates in `Cargo.lock`, `clients/typescript/package.json`, its `package-lock.json` and `CLIENT_VERSION` in `clients/typescript/src/client.ts` (which the client reports to the server), and `clients/studio/package.json` and its `package-lock.json`. Then run `cargo xtask changelog-release VERSION`. Merge that.
2. Start the release, either way:
   - **From the Actions tab:** open **Release**, choose **Run workflow** on `main`, tick the parts to release, tick **publish**, leave **bump** at `none` and set **version** to `0.1.0`. The parts are:

     | Part | What it makes |
     | --- | --- |
     | **docker** (ticked by default) | The Docker image, with Urðr Studio inside, pushed to GHCR. Enough for `docker compose up` (`docs/studio/running.md`) |
     | **studio** | `urdr-studio-VERSION.zip`, for running Studio from `urdr serve --studio DIR` without Docker, and `urdr-studio-app-VERSION.zip`, the offline app |
     | **binaries** | The four `urdr` archives. Also runs the tests on macOS and Windows, which cost more runner minutes |
     | **npm** | `urdr-client-VERSION.tgz`, to publish to npm by hand |

     The workflow tests and builds the latest `main`, and only when everything has passed does it create the tag `v0.1.0` on that commit and publish: the image to GHCR, and the other parts as a draft GitHub release. A failed run leaves no tag, so it can simply be run again. Each version is released once, so tick every part that version needs.
   - **By pushing a tag:** `git tag v0.1.0 && git push origin v0.1.0` on the merge commit.

   Either way the workflow refuses a version that does not match both files, and a tag that already exists.
3. When the workflow is green, the image is on GHCR and a draft release with the archives is on the Releases page. A version with a hyphen (`0.1.0-alpha.1`) is marked as a pre-release and does not move the image's `latest` tag.
4. Check the draft and publish it.
5. Publish the npm package by hand from the release's `urdr-client-VERSION.tgz`, so npm gets exactly the tested file:

   ```sh
   npm login
   npm publish urdr-client-0.1.0.tgz              # a release
   npm publish urdr-client-0.1.0-alpha.1.tgz --tag alpha   # a pre-release
   ```

   The first publish needs the `urdr` organisation on npmjs.com, which owns the `@urdr` scope. `package.json` sets public access, so scoped publishing needs no `--access` flag.

## Image-only release

To publish only the Docker image, after setting the version run **Release** from the Actions tab with only **docker** ticked, or push an `image-v` tag instead of a `v` tag: `git tag image-v0.1.0 && git push origin image-v0.1.0`. The workflow then runs the Linux tests, builds only the Linux binary, tests the image with the slice 1 scenario and pushes it to GHCR as `VERSION` (and `latest`, unless the version has a hyphen). It uses no macOS or Windows runners and makes no GitHub release, so there are no archives, npm package or Studio zip to publish. The version must still match `Cargo.toml` and `package.json`. A later full release of the same version can be made by pushing `vVERSION` on the same commit; it pushes the same image tag again.

The first GHCR push creates a private package. To let anyone pull the image, set its visibility to public once under the package's settings on GitHub.
