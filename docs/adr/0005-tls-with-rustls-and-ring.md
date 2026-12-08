# 5. TLS in the clients: rustls with the ring provider

- **Status:** Accepted
- **Date:** 2026-12-08

## Context

Phase 10 lets `gw` and the daemon reach an `https://` server or cache and verify its
certificate ([`graftwood-network-tiers.md`](../specs/graftwood-network-tiers.md)). The
packages include static musl builds, so the library must not need a C library the static
build cannot provide, and `graftwood-proto` must stay free of transports. `ureq` is already
the only HTTP client in the workspace.

## Decision

Enable `ureq`'s `rustls` feature: `rustls` with the `ring` provider and Mozilla's root
bundle (`webpki-roots`). No second HTTP client and no native TLS.

- `ring` builds with the `musl-gcc` the static packages already use; `aws-lc-rs` needs a
  heavier C and assembly toolchain.
- The platform verifier would pull a per-OS native dependency that does not cross to the
  static build, and its trust store is the one the user's machine, or an intercepting proxy,
  controls; the bundle is the same on every machine.
- `--ca-file` replaces the bundle for a connection, so a private server cannot be
  impersonated by a certificate from a public CA. There is no option to skip verification.

## Consequences

- `gw` grows from 2.3 MB to 4.0 MB on macOS arm64 (release, thin LTO): the cost of carrying a
  TLS stack and a root bundle in every client.
- A new dependency tree (`rustls`, `ring`, `webpki-roots`, `rustls-pki-types`), covered by
  `cargo deny` and the license notices.
- The server and the cache speak no TLS. They sit behind a proxy or load balancer, as the
  spec says.
