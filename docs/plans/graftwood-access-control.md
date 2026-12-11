# Plan: Access control

- **Status:** Done (phase 21)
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

- [x] 1. Tokens and rules, with no server wiring: the file format, create/revoke, hashing, expiry,
  the route table, ref patterns, path prefixes. A model test compares the rules with a brute force on
  random tokens.
- [x] 2. The server: the middleware, `--tokens-file`, `whoami`, `tokens` subcommands, handler checks,
  attribution, the startup rule; integration tests over HTTP for every route class.
- [x] 3. The client: credentials, sending, `gw login|logout|whoami`, the daemon's header and the
  cache's upstream token; the origin rules.
- [x] 4. The skill and docs; the simulation is unaffected, since the engine is untouched.
- [x] 5. Records: spec Implemented, plan Done with a mutation table, ROADMAP, indexes.

## What changed in the build

- **No gateway and no new dependency.** The server checks tokens itself, with the BLAKE3 the engine already
  uses and `/dev/urandom` for the secret; the only change to the workspace's dependencies is axum's
  `matched-path` feature, which lets the middleware ask which route a request matched.
- **One table, enforced twice.** `auth/rules.rs` maps each method and route pattern to what it needs and a
  route without a rule needs a scope nobody has. A unit test reads the router's source for every registered
  route and fails if one has no rule, and an HTTP test compares the server with a model written from the spec
  across every route and eight scope sets.
- **The guard runs before the body is read,** as a `route_layer`; the handlers whose rule depends on the body
  (the ref a `Land` names, the paths a changeset changes) ask the `Caller` it inserted.
- **A path-limited token cannot rebase, revert, or land,** as specified: those replay changes it did not
  write. Moving a ref with `UpdateRef` writes none, and is allowed with a `land` scope.
- **Where the client attaches the token moved.** The first version put it in `Cli::client`, which the working-copy
  commands (`commit`, `update`, `restore`, `status`) bypass; it is now in `Link::client`, which they all use, so
  the origin rule is in one place. `Link` is told which server the user named, and only that one gets
  `GRAFTWOOD_TOKEN`.
- **A client's `{:?}` never prints a token:** the credential is a type whose `Debug` is `Secret(..)`.
- **The daemon sends no credential to a cache.** With a regional cache as its object source it passes the client's
  header to the server only; the cache, being inside the trust boundary, reads and serves without one.
- **The kind of a credentials error** is a new `gw` error, `Credentials`, taught in the skill's recovery table beside
  `Unauthenticated` and `PermissionDenied`, and `gw` now asks for 0.2.10 or later.
- **Not built:** recording who landed, per-token rate limits, a credential store of the operating system, a
  management route; see the spec's open questions.

## Mutation checks

| Guard | Mutation | Caught by |
| --- | --- | --- |
| A route without a rule is refused | the default made `read` | `every_route_has_a_rule_and_an_unknown_one_is_closed` |
| An expired token is refused | the expiry check dropped | `every_route_but_the_health_check_and_the_version_refuses_a_caller_with_no_valid_token` |
| A prefix pattern needs the slash | the slash check dropped | `a_pattern_is_a_name_a_prefix_or_everything` |
| A path limit compares whole components | the slash check dropped | `a_path_limit_compares_whole_components` |
| A path-limited token cannot land | the check removed | `a_path_limit_allows_changes_under_its_prefixes_and_forbids_replaying_anyone_elses` |
| The principal is stamped | the stamp removed | `the_principal_is_recorded_on_what_a_token_creates_and_cannot_be_set_by_the_client` |
| A client cannot set `principal` | the refusal removed | the same test |
| A world-readable tokens file is refused | the mode check removed | `a_server_does_not_start_on_a_tokens_file_it_cannot_use` |
| A changed file is reloaded | the reload skipped | `a_revoked_token_stops_working_and_a_corrupted_file_keeps_the_last_good_set` |
| `whoami` needs only a valid token | made to need `read` | `a_model_of_the_spec_agrees_with_the_server_for_every_route_and_scope_set` |
| A `401` carries a challenge | the header dropped | `an_unauthenticated_answer_carries_a_bearer_challenge_and_a_denial_does_not` |
| The environment's token goes only to a named server | the condition dropped | `a_token_goes_only_to_the_origin_it_belongs_to` |
| A token is stored per origin | any origin's token returned | `a_token_is_kept_for_its_origin_and_only_that_origin` |
| The daemon passes the credential on | the header dropped | `the_daemon_passes_on_the_clients_credential_and_holds_none_of_its_own` |
| The cache sends its token | the token not attached | `the_cache_reads_with_its_own_token_and_serves_its_clients_without_one` |
