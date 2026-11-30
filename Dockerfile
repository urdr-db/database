# syntax=docker/dockerfile:1
# The urdr server image (P1-26, decision 73), with Urðr Studio (ST-05).
#
# The image holds the static Linux binary that the release workflow
# builds and a released Urðr Studio, nothing else. Studio is built in its
# own repository, urdr-db/studio (decision `studio-repository`); the
# release named in studio.lock is downloaded and checked first:
#
#   cargo build --release --locked -p urdr-server --target x86_64-unknown-linux-musl
#   scripts/fetch-studio.sh
#   docker build -t urdr .
#
# `--target headless` builds the same image without Studio: only the
# binary, serving no /studio/. It needs no Studio download.
#
#   docker build --target headless -t urdr:headless .
#
# Data lives in the /data volume; the server runs as the distroless
# `nonroot` user (65532) and serves Studio under /studio/. See "Docker"
# in docs/server.md.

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
COPY dist/studio /usr/share/urdr/studio
CMD ["serve", "--data-dir", "/data", "--listen", "0.0.0.0:7878", "--studio", "/usr/share/urdr/studio"]
