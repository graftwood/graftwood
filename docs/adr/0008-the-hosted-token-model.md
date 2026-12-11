# 8. The hosted token model

- **Status:** Proposed
- **Date:** 2026-12-11

## Context

Access control (v0.2.10) lets a server require scoped, expiring bearer tokens from a tokens file, one repository
per server. A hosted platform has many repositories and many people. The hosting design leaves open whether a
person holds one token for all their repositories and who checks it.

What the server enforces is already right: scopes (`read`, `write`, `land:REF`), path limits, expiry, and the
principal stamped on what it creates. What a platform needs added is a way to give it a principal and scopes it
did not read from its own file.

## Options

1. **Per-repository token files.** The control plane writes each repository's file. Works today and for the
   first milestone. A person holds one token per repository; revoking means editing many files; the control
   plane has no central view of tokens.
2. **Central opaque tokens, checked by a gateway.** The control plane stores each token, hashed, with the
   repositories and scopes it allows. The gateway looks it up (cached, invalidated on change) and forwards the
   principal, scopes, and path limits to the repository's server in headers, over a Unix socket the server is told to
   trust. The server still applies every rule. One token works everywhere the person may go, revocation is one row.
   Needs one Graftwood change: a **trusted-gateway mode**.
3. **Central signed tokens, checked by the server.** The control plane signs a token (principal, repository,
   scopes, expiry); each server verifies the signature against a public key. No trusted headers and no lookup, so a
   server is self-enforcing. Revocation needs short lifetimes or a denylist; adds signing keys and a crypto
   dependency to the server.

## Decision (proposed)

Option 1 for the skeleton, then option 2, keeping the token format opaque so option 3 can be added later as a
second kind.

- **Trusted-gateway mode (Graftwood):** `graftwood-server --trust-gateway` accepts the principal, scopes, and path
  limits from `X-Graftwood-Principal`, `X-Graftwood-Scopes`, and `X-Graftwood-Paths` **only on a Unix-socket
  connection**, never on a TCP one, and never together with `--tokens-file` on the same listener. The gateway
  removes those headers from every inbound request, so an outsider cannot set them. The rule table, the guard, and
  attribution are unchanged: the headers replace the token lookup and nothing else.
- **Tokens are per person and per purpose:** a user token (from a device-code login, short-lived, renewed by
  logging in again), a deploy token (one repository, read by default, for a machine), and a platform service
  credential that never reaches a user. A token that lands on a protected ref is the platform's alone, as the hosting
  design requires.
- **The credentials file** keys a token by remote prefix (ADR 7), so one token for the platform origin works for every
  repository on it.
- The device-code `gw login` is a Graftwood change after the gateway exists; until then `gw login < token-file`.

## Consequences

- One small server change (the trusted-gateway mode) and one client change (login by device code), both with
  tests that show an outsider cannot set the headers.
- The control plane's schema carries tokens, repositories, scopes, and expiry from the first accounts milestone.
- The server keeps enforcing; compromising the gateway exposes what the gateway can ask for, not a bypass of the
  rules for a server reached another way.
- Option 3 stays open for self-hosted deployments that issue tokens without a gateway.
