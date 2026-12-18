# Running the graftwood server container

The release workflow publishes `ghcr.io/graftwood/graftwood-server` for
`linux/amd64` and `linux/arm64` (ADR 0084). Pre-releases and stable releases
are tagged `vX.Y.Z`, `X.Y` and (stable only) `latest`; every push to `main`
publishes `edge`.

## Run

```sh
docker run --rm -p 7878:7878 -p 7879:7879 \
  -e GRAFTWOOD_TOKEN=a-long-random-token \
  -v graftwood-data:/var/lib/graftwood \
  ghcr.io/graftwood/graftwood-server:v0.1.0
```

Or with the Compose file under `deploy/docker` (edit the image tag and token).
The default configuration listens plainly on port 7878 and health on 7879;
put the server behind a TLS-terminating proxy or mount a TLS-enabled
`server.toml` at `/etc/graftwood/server.toml`. Data lives in
`/var/lib/graftwood`; the root filesystem can be read-only:

```sh
docker run --rm --read-only --tmpfs /tmp \
  -v graftwood-data:/var/lib/graftwood \
  -e GRAFTWOOD_TOKEN=... ghcr.io/graftwood/graftwood-server:v0.1.0
```

Environment variables: `GRAFTWOOD_TOKEN`, `GRAFTWOOD_LISTEN_TCP`,
`GRAFTWOOD_DATABASE`, `GRAFTWOOD_BLOBS_PATH`, `GRAFTWOOD_HEALTH_LISTEN`,
`GRAFTWOOD_LOG_FORMAT`, and the S3 keys `GRAFTWOOD_S3_ACCESS_KEY`,
`GRAFTWOOD_S3_SECRET_KEY` (plus `GRAFTWOOD_S3_SESSION_TOKEN`); S3 itself is
configured in a mounted config with `[storage.blobs] kind = "s3"`.
`/livez` and `/readyz` are on port 7879; the image's `HEALTHCHECK` uses
`graftwood-server --config /etc/graftwood/server.toml health`. `SIGTERM`
starts the graceful shutdown.

## Verify a pulled image

Every image has:

- a keyless signature made with the GitHub Actions OIDC identity
  (`sigstore/cosign`);
- a build provenance attestation attached in the registry
  (`actions/attest-build-provenance`);
- an SPDX SBOM in the release assets (`image-sbom.spdx.json`) and attached as
  a cosign attestation;
- a Trivy scan of HIGH/CRITICAL vulnerable packages that gated the release.

```sh
gh attestation verify oci://ghcr.io/graftwood/graftwood-server:v0.1.0 \
  --owner graftwood
cosign verify ghcr.io/graftwood/graftwood-server:v0.1.0 \
  --certificate-identity-regexp 'https://github\.com/graftwood/graftwood-fresh/.*' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
cosign verify-attestation ghcr.io/graftwood/graftwood-server:v0.1.0 \
  --type spdxjson \
  --certificate-identity-regexp 'https://github\.com/graftwood/graftwood-fresh/.*' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com
```

An `edge` image is built from `main` and is not a release; verify its
provenance the same way but do not treat it as a stable version.
