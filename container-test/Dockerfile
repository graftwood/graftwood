FROM debian:12 AS build
RUN mkdir -p /tmp/data
FROM gcr.io/distroless/cc-debian12:nonroot
COPY graftwood-server /usr/local/bin/graftwood-server
COPY --from=build --chown=65532:65532 /tmp/data /var/lib/graftwood
COPY server.toml /etc/graftwood/server.toml
USER 65532:65532
VOLUME ["/var/lib/graftwood"]
ENV GRAFTWOOD_LISTEN_TCP=0.0.0.0:7878 GRAFTWOOD_HEALTH_LISTEN=0.0.0.0:7879 GRAFTWOOD_DATABASE=/var/lib/graftwood/meta.db GRAFTWOOD_BLOBS_PATH=/var/lib/graftwood/blobs GRAFTWOOD_LOG_FORMAT=json
EXPOSE 7878 7879
STOPSIGNAL SIGTERM
HEALTHCHECK --interval=10s --timeout=3s --start-period=5s --retries=3 CMD ["/usr/local/bin/graftwood-server", "--config", "/etc/graftwood/server.toml", "health"]
ENTRYPOINT ["/usr/local/bin/graftwood-server"]
CMD ["--config", "/etc/graftwood/server.toml"]
