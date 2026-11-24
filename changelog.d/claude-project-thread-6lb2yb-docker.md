- `studio`: `Dockerfile.studio` puts a Studio built from the checkout on an
  existing server image, any published tag (`URDR_TAG`, `latest` by
  default) or another image (`URDR_BASE`), so trying Studio in Docker
  needs no Rust; a rebuild after a Studio change takes seconds (decision
  `studio-docker-layer`). The new "Studio image" workflow checks it on
  pull requests and, run by hand, builds onto a chosen tag and keeps the
  image as an artifact. The main `Dockerfile` installs npm packages in a
  cached layer of their own.
