- `studio`: `Dockerfile.studio` puts a Studio built from the checkout on an
  existing server image, the latest release by default, so trying Studio
  in Docker needs no Rust; a rebuild after a Studio change takes seconds
  (decision `studio-docker-layer`). The main `Dockerfile` installs npm
  packages in a cached layer of their own.
