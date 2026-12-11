# Plan: Access control

- **Status:** In progress (phase 21)
- **Specification:** [`../specs/graftwood-access-control.md`](../specs/graftwood-access-control.md)
- **Builds on:** [`graftwood-network-tiers.md`](graftwood-network-tiers.md), whose daemon and cache it
  touches, and [`graftwood-client-daemon.md`](graftwood-client-daemon.md).

## Goal

A server that requires scoped, expiring tokens; `gw login`, `whoami`, and `logout`; a daemon that
forwards the credential and a cache that carries its own to its upstream.

## Non-goals

As in the spec: users and sign-in, read rules below the repository, TLS, rate limits, a gateway.

## Design

- `graftwood-server/src/auth/`: `tokens.rs` (the token file: parse, write atomically with mode 0600,
  the hash index, a reload that checks the modification time once a second), `rules.rs` (the one table of
  routes and what each needs: `Need::{Open, Read, Write, Land, Closed}`, and the ref-pattern match and path
  prefix check), `mod.rs` (the middleware that reads `Authorization`, finds the principal, and answers
  `401` before the body is read), `types.rs`. Handlers that depend on the body (`UpdateRef`'s ref is in the
  URL, `Land`'s in the body, a changeset's paths in the body) ask `principal.may_land(ref)` and
  `may_change(paths)` after parsing.
- `graftwood-server/src/tokens/`: the `tokens create|list|revoke` subcommands, reading the OS random
  source from `/dev/urandom` and printing the token once.
- `graftwood-proto`: `WhoAmI` payload; protocol 1.8; `ErrorBody` codes `Unauthenticated` and
  `PermissionDenied` documented.
- `graftwood-server`: `GET /v1/whoami`; `--tokens-file`; the startup line and the
  `--allow-remote-clients` rule; attribution (`principal` metadata, refused if client-set).
- `graftwood` (`gw`): a `Credentials` module (the file, the origin key, the mode check), the
  client sends `Authorization` to the origin it was stored for, `gw login | logout | whoami`, and the
  error text for `401` and `403`.
- `graftwood-daemon`: forwards `Authorization` upstream. `graftwood-cache`: `--upstream-token-file`.
- Docs: API spec, network security and hosting specs, the skill (commands and recovery), an
  operator section in `docs/tiers.md`.

## Tasks

- [ ] 1. Tokens and rules, with no server wiring: the file format, create/revoke, hashing, expiry,
  the route table, ref patterns, path prefixes. A model test compares the rules with a brute force on
  random tokens.
- [ ] 2. The server: the middleware, `--tokens-file`, `whoami`, `tokens` subcommands, handler checks,
  attribution, the startup rule; integration tests over HTTP for every route class.
- [ ] 3. The client: credentials, sending, `gw login|logout|whoami`, the daemon's header and the
  cache's upstream token; the origin rules.
- [ ] 4. The skill and docs; the simulation is unaffected, since the engine is untouched.
- [ ] 5. Records: spec Implemented, plan Done with a mutation table, ROADMAP, indexes.

## Mutation checks

Recorded when the tasks are done.
