# 0084: Server container image

Status: Accepted. Roadmap: 11.25.

## Decision

- **One image, for the server:** `ghcr.io/graftwood/graftwood-server`. The cache and daemon are not containerised (ADR 0083).
- **Build:** a multi-stage Dockerfile builds `graftwood-server` in `rust:1.100.1-bookworm` with `--release --locked`, then copies only the binary and the default configuration into `gcr.io/distroless/cc-debian12:nonroot` (glibc and CA certificates, no shell, UID 65532). The image is reproducible with the same `SOURCE_DATE_EPOCH` and path remapping as the other release artifacts.
- **Layout:** binary `/usr/local/bin/graftwood-server`, configuration `/etc/graftwood/server.toml` (read-only), data `/var/lib/graftwood` as a volume. The default configuration listens on `0.0.0.0:7878` with `GRAFTWOOD_TOKEN` required and `allow_insecure = true` (documented for a trusted network or a TLS-terminating proxy); health on `0.0.0.0:7879`. Production deployments mount a TLS-enabled configuration and their own secret files; the root filesystem can be read-only because only the data volume is written (and `/tmp` as a tmpfs if backups are used).
- **Settings from the environment:** `GRAFTWOOD_TOKEN` (required for authentication with the default config), `GRAFTWOOD_LISTEN_TCP`, `GRAFTWOOD_DATABASE`, `GRAFTWOOD_BLOBS_PATH`, `GRAFTWOOD_HEALTH_LISTEN`, `GRAFTWOOD_LOG_FORMAT`, and the S3 keys `GRAFTWOOD_S3_ACCESS_KEY`, `GRAFTWOOD_S3_SECRET_KEY`, `GRAFTWOOD_S3_SESSION_TOKEN`; the last four configure S3 by mounting a config with `[storage.blobs] kind = "s3"`.
- **Health check:** `graftwood-server --config /etc/graftwood/server.toml health` asks the health endpoint and exits 0 only when it is well, built into the binary so distroless needs no curl. The Dockerfile has a `HEALTHCHECK`; Kubernetes uses `/livez` and `/readyz` on port 7879.
- **Signals and ports:** `STOPSIGNAL SIGTERM`; the server drains for `shutdown_delay_secs` and finishes requests for `shutdown_grace_secs` (ADR 0022); `EXPOSE 7878 7879`.
- **OCI labels:** title, description, source, version, revision, created time and Apache-2.0 licence; `org.opencontainers.image.*` keys.
- **Tags:** `vX.Y.Z` for every release (including pre-releases), `X.Y` for the latest patch of a minor, `edge` for every push to `main`, and `latest` only for the newest stable release (never a pre-release).

## Why

The server is the component that benefits from a container: it is a stateless process apart from its data volume and is usually deployed on a host with a container runtime. Distroless with the C runtime fits a dynamically linked glibc binary (the `zstd` C code is inside the binary) and leaves no shell or package manager to exploit. A small binary healthcheck keeps the health contract identical across Docker and Kubernetes without adding tools to the image.

## Consequences

- `docs/container.md` and `deploy/docker/compose.yaml` show the run/Compose shape, volumes, environment and verification.
- The default image is unauthenticated unless `GRAFTWOOD_TOKEN` is set; the startup check refuses a non-loopback plain listener without a token (unless `allow_insecure` is explicitly set in the shipped config).
- Publishing and signing (11.28, 11.29) and tests (11.30) depend on this image.

## Open

- A distroless alternative with a different libc, or a custom CA bundle, if a deployment needs it.
