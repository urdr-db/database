# Studio goes on a built server image for fast Docker builds

Taken on 24 Nov 2026, for track ST.

Building the server image needs the static Linux binary of the server, a
full release build of the Rust workspace, and Studio's schema validator,
also Rust. Trying a change to Studio inside Docker should not wait for
either. `Dockerfile.studio` builds Studio from the checkout with Node only
and copies it over the Studio of a server image that already exists,
`ghcr.io/silencesys/urdr:latest` by default. The main `Dockerfile` and the
release are unchanged in what they produce; both now install npm packages
in a layer of their own with npm's cache kept between builds, so a
change to Studio's code does not install them again.

- **Any published version as the base.** `URDR_BASE` names the image and
  `URDR_TAG` its tag, so a release candidate, which is never tagged
  `latest`, works as well as a release. The `studio-image.yml` workflow
  offers the same choice when run by hand and keeps the built image as an
  artifact.
- **Checked in CI without making the image public.** CI runs in this
  repository, whose release workflow pushed the image, so its
  `GITHUB_TOKEN` with `packages: read` may pull it. On pull requests that
  touch Studio, `studio-image.yml` builds onto `latest` and checks that
  the server serves the new Studio. Locally, `docker login ghcr.io` with
  a token that may read packages does the same.
- **The server is the base image's.** A Studio change that needs a newer
  server does not work on the latest release; use an image built from
  the checkout as the base, or the full build.
- **Without the validator** unless it was built beforehand: the build
  says so, and that Studio does not check project files against their
  schemas.
- **Considered and set aside for now:** building the server inside
  Docker with cargo-chef and BuildKit cache mounts. It makes the whole
  image one command and reuses compiled dependencies, but the first
  build stays long, the Dockerfile grows a Rust toolchain stage, and the
  cache takes several gigabytes. It can follow if full images are still
  too slow.

Nothing changes in the server, the protocol or the release workflow.
