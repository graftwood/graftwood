# graftwood-server container image (ADR 0084).
# syntax=docker/dockerfile:1

FROM rust:1.100.1-bookworm AS build
ARG SOURCE_DATE_EPOCH=0
ARG GIT_COMMIT=unknown
ENV CARGO_INCREMENTAL=0
WORKDIR /src
COPY Cargo.toml Cargo.lock ./
COPY crates ./crates
COPY LICENSE README.md ./
RUN mkdir -p /tmp/data && \
    build_date=$(date -u -d "@${SOURCE_DATE_EPOCH}" +%Y-%m-%d 2>/dev/null || echo unknown) && \
    GRAFTWOOD_BUILD_DATE="$build_date" GRAFTWOOD_BUILD_COMMIT="$GIT_COMMIT" \
    RUSTFLAGS="--remap-path-prefix=/src=/graftwood --remap-path-prefix=/usr/local/cargo=/cargo" \
    cargo build --release --locked -p graftwood-server --bin graftwood-server

FROM gcr.io/distroless/cc-debian12:nonroot
ARG VERSION=0.0.0
ARG GIT_COMMIT=unknown
ARG BUILD_DATE=unknown
LABEL org.opencontainers.image.title="graftwood-server" \
      org.opencontainers.image.description="graftwood authoritative server" \
      org.opencontainers.image.source="https://github.com/graftwood/graftwood-fresh" \
      org.opencontainers.image.version="$VERSION" \
      org.opencontainers.image.revision="$GIT_COMMIT" \
      org.opencontainers.image.created="$BUILD_DATE" \
      org.opencontainers.image.licenses="Apache-2.0"
COPY --from=build /src/target/release/graftwood-server /usr/local/bin/graftwood-server
COPY --from=build --chown=65532:65532 /tmp/data /var/lib/graftwood
COPY packaging/docker/server.toml /etc/graftwood/server.toml
USER 65532:65532
VOLUME ["/var/lib/graftwood"]
ENV GRAFTWOOD_LISTEN_TCP=0.0.0.0:7878 \
    GRAFTWOOD_HEALTH_LISTEN=0.0.0.0:7879 \
    GRAFTWOOD_DATABASE=/var/lib/graftwood/meta.db \
    GRAFTWOOD_BLOBS_PATH=/var/lib/graftwood/blobs \
    GRAFTWOOD_LOG_FORMAT=json
EXPOSE 7878 7879
STOPSIGNAL SIGTERM
HEALTHCHECK --interval=10s --timeout=3s --start-period=5s --retries=3 \
    CMD ["/usr/local/bin/graftwood-server", "--config", "/etc/graftwood/server.toml", "health"]
ENTRYPOINT ["/usr/local/bin/graftwood-server"]
CMD ["--config", "/etc/graftwood/server.toml"]
