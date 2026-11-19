# The urdr server image (P1-26, decision 73).
#
# The image holds the static Linux binary that the release workflow
# builds, nothing else: build it first, then the image.
#
#   cargo build --release --locked -p urdr-server --target x86_64-unknown-linux-musl
#   docker build -t urdr .
#
# Data lives in the /data volume; the server runs as the distroless
# `nonroot` user (65532). See "Docker" in docs/server.md.

FROM busybox:1.37 AS layout
RUN mkdir -p /data && chown 65532:65532 /data && chmod 0700 /data

FROM gcr.io/distroless/static-debian12:nonroot
ARG URDR_BINARY=target/x86_64-unknown-linux-musl/release/urdr
COPY --from=layout --chown=65532:65532 /data /data
COPY --chmod=0755 ${URDR_BINARY} /usr/local/bin/urdr
VOLUME ["/data"]
EXPOSE 7878
USER 65532:65532
ENTRYPOINT ["/usr/local/bin/urdr"]
CMD ["serve", "--data-dir", "/data", "--listen", "0.0.0.0:7878"]
