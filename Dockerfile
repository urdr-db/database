# syntax=docker/dockerfile:1
# The urdr server image (P1-26, decision 73), with Urðr Studio (ST-05).
#
# The image holds the static Linux binary that the release workflow
# builds and a built Studio, nothing else: build the binary and Studio's
# schema validator first, then the image, which builds Studio in its first
# stage with the validator already built (decision `offline-validation`).
#
#   cargo build --release --locked -p urdr-server --target x86_64-unknown-linux-musl
#   cargo xtask build-wasm clients/studio/src/validator/pkg
#   docker build -t urdr .
#
# `--target headless` builds the same image without Studio: only the
# binary, serving no /studio/. It needs neither Node nor the validator.
#
#   docker build --target headless -t urdr:headless .
#
# Data lives in the /data volume; the server runs as the distroless
# `nonroot` user (65532) and serves Studio under /studio/. See "Docker"
# in docs/server.md and docs/studio/running.md.

FROM node:22-bookworm-slim AS studio
WORKDIR /src
# Packages first, in their own layer, so a change to Studio's or the
# client's code does not install them again; the npm cache also stays
# between builds.
COPY clients/typescript/package.json clients/typescript/package-lock.json clients/typescript/
COPY clients/studio/package.json clients/studio/package-lock.json clients/studio/
RUN --mount=type=cache,target=/root/.npm \
    cd clients/typescript && npm ci --no-audit --no-fund \
 && cd ../studio && npm ci --no-audit --no-fund
COPY clients/typescript clients/typescript
RUN cd clients/typescript && npm run build
# Studio's Guides page is built from the user guide.
COPY docs/guide docs/guide
COPY clients/studio clients/studio
RUN cd clients/studio && npm run build

FROM busybox:1.37 AS layout
RUN mkdir -p /data && chown 65532:65532 /data && chmod 0700 /data

# The server alone. The server serves Studio only when given a folder
# (`--studio`), so leaving the folder and the flag out is all it takes.
FROM gcr.io/distroless/static-debian12:nonroot AS headless
ARG URDR_BINARY=target/x86_64-unknown-linux-musl/release/urdr
COPY --from=layout --chown=65532:65532 /data /data
COPY --chmod=0755 ${URDR_BINARY} /usr/local/bin/urdr
VOLUME ["/data"]
EXPOSE 7878
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/urdr"]
CMD ["serve", "--data-dir", "/data", "--listen", "0.0.0.0:7878"]

# The default image: the server with Studio. Last, so a plain
# `docker build .` builds it.
FROM headless AS with-studio
COPY --from=studio /src/clients/studio/dist /usr/share/urdr/studio
CMD ["serve", "--data-dir", "/data", "--listen", "0.0.0.0:7878", "--studio", "/usr/share/urdr/studio"]
