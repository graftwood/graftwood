# Graftwood access control

- **Status:** Implemented (phase 21)
- **Owner:** Maintainers
- **Parent spec:**
  [`graftwood-architecture.md`](graftwood-architecture.md#delivery-phases)
- **Related:** [`graftwood-hosting.md`](graftwood-hosting.md) (the product-facing design this builds the
  server half of), [`graftwood-network-security.md`](graftwood-network-security.md),
  [`graftwood-api.md`](graftwood-api.md), [`graftwood-client-daemon.md`](graftwood-client-daemon.md)
- **Plan:** [`../plans/graftwood-access-control.md`](../plans/graftwood-access-control.md)
- **Phase:** 21 of the [delivery phases](graftwood-architecture.md#delivery-phases)

A server can **require a token** on every request, and each token says who it is, what it may do, and
for how long. Without that, nothing on a network identifies callers, so the server refuses to listen
there without a flag that admits it. This spec makes the first half of the [hosting
spec](graftwood-hosting.md) real inside the server, with no gateway and no product: bearer tokens kept in
a file the operator manages, checked on every request, with the scopes and path limits the hosting spec
describes.

## Problem

The server trusts every caller. It listens on loopback by default, refuses another address without
`--allow-remote-clients`, and says so on startup. That makes a team server, a CI server, or any host with
more than one user unsafe: anyone who can reach it can read every file and move any ref. An agent given
access to a repository has all of it. There is no way to give an agent read access only, or write access
to one directory, or to let it propose changes and not land them. `PermissionDenied` is specified in the
API spec and has never been returned.

## Goals

- **Closed by choice, open by default.** A server given a token file requires a valid token on every
  request but the health check and the version. A server given none behaves as it does today.
- **Least privilege per token:** read, write, and landing on named refs are separate scopes; a token can
  be limited to path prefixes when it creates changesets; every token expires.
- **Enforced in the server, for every route.** A route added later without a rule is refused by default.
- **Secrets are handled like secrets:** shown once, stored as a hash, never in a URL, a log, or a
  changeset, and sent only to the origin they were issued for.
- **Attribution that cannot be forged:** the server records the principal on the changesets it is asked
  to create.
- **Revocation within a second,** without a restart.
- **No new dependency:** tokens come from the operating system's random source and are hashed with
  BLAKE3, which the engine already uses.

## Non-goals

- **Users, organizations, sign-in, SSO, a browser flow, and SSH-key login.** A token is issued by the
  operator or by a product that writes the file; the [hosting spec](graftwood-hosting.md) owns the rest.
- **Read control below the repository.** `read` is all of the repository. Per-path and per-blob read
  rules wait on a design for blobs that appear under many paths (the hosting spec's open question).
- **TLS in the server.** The connection is still plain HTTP; put TLS in front, as the network tiers spec
  says. A token on a plain connection can be read by whoever sees it, and `gw` still refuses
  `http://` to a non-loopback host unless told not to.
- **Rate limits and lockout per caller, quotas, and an event stream.**
- **A gateway or mutual TLS between a gateway and the server.** Not needed for a token the server checks
  itself.
- **Protecting a cache or a daemon.** See [Tiers](#tiers).

## Proposed behavior

### Open and closed servers

`graftwood-server --tokens-file PATH` (`GRAFTWOOD_TOKENS_FILE`) makes a server **closed**. The file must
exist and parse, or the server does not start. Without the flag the server is **open**, exactly as
before. A closed server may listen on a non-loopback TCP address without `--allow-remote-clients`, and
prints that authentication is on and that the connection is not encrypted. An open server keeps the flag
and its warning.

### Tokens

A token is the text `gw1_` and 43 characters of base64url (256 random bits from the operating system),
sent as `Authorization: Bearer TOKEN`. The file stores, for each token:

| Field | Meaning |
| --- | --- |
| `id` | the first 12 hex characters of the BLAKE3 hash of the token: a name safe to show and log |
| `hash` | the full BLAKE3 hash, hex: the only thing the file keeps of the secret |
| `principal` | `{ id, kind }`, with `kind` one of `user`, `agent`, `service`; `id` is 1 to 64 characters of `[a-z0-9._-]` |
| `scopes` | a non-empty list of `read`, `write`, `land:PATTERN` |
| `paths` | optional list of path prefixes (see below) |
| `expires` | milliseconds since the epoch; always present |
| `created` | milliseconds since the epoch |

The token is never in the file, in a log line, in an error message, or in a changeset. Lookups are by
hash, so a request's token is compared by a hash lookup, not by comparing secrets.

**Managing tokens** is the server binary's other job:

```sh
graftwood-server tokens create --file F --principal ci-bot --kind agent \
    --scope read --scope write --scope land:main --path services/api --expires 30d
graftwood-server tokens list   --file F     # id, principal, scopes, paths, expiry; never a secret
graftwood-server tokens revoke --file F ID  # by id, or by principal with --principal
```

`create` prints the token once, on standard output, and nothing else on that stream. `--expires` is
required (`30d`, `12h`, `90m`) and at most 365 days: there are no tokens without an end. The file is
created with mode `0600`, replaced atomically on every change, and refused, at startup and on reload, if
other users can read or write it. A change takes effect within one second: the server checks the file's
modification time at most once a second, and keeps the last good set, with one line on standard error, if
a reload finds the file unreadable, so a bad edit cannot open or lock the server.

### Scopes

| Scope | Allows |
| --- | --- |
| `read` | every read: refs, history, snapshots, files, diffs, blame, object fetches, `whoami` |
| `write` | uploading blobs, creating changesets and chains, `Rebase`, `Revert` |
| `land:PATTERN` | moving a matching ref: `UpdateRef` and `Land`, and the rebase a landing does |

The scopes are independent: `write` does not imply `read`, and `land` does not imply either. A CI token
that builds a change and lands it has `read`, `write`, `land:main`. A reviewer's agent has `read`. A
patch-submitting agent has `read`, `write` and lands nothing; someone else lands its changeset.

A ref `PATTERN` is an exact name (`main`), a prefix ending in `/*` (`release/*` is every ref below
`release/`, at any depth), or `*` for every ref. Nothing else is a pattern; the others are refused when the
token is created.

**Path limits.** A token with `paths` may create changesets (`CreateChangeset`, `CreateChain`) only when
every change's path is one of the prefixes or below it, compared by whole path components
(`services/api` allows `services/api/x.rs`, not `services/api-old/x.rs`). It may not `Rebase`, `Revert`, or
`Land`: those replay changes it did not write, and a limit it cannot check is one it must not pass. Reads
are not limited.

**Default refusal.** Every route has a rule in one table, and a route without a rule is `403`. A new
route cannot be served by forgetting to guard it.

### Answers

| Case | Status | Code |
| --- | --- | --- |
| no `Authorization` header, a header that is not `Bearer`, an unknown, revoked, or expired token | `401` | `Unauthenticated` |
| a valid token without the scope, or a path outside its limit | `403` | `PermissionDenied` |

A `401` carries `WWW-Authenticate: Bearer`. The messages say which of the two it was and, for `403`, what
was needed (`token ci-bot needs the scope land:main`). They never say whether a token exists, was revoked,
or has expired, beyond "not valid": one message for all three. `GET /healthz` and `GET /v1/version` need no
token: they carry no repository content and a client needs the version before it can bind.

A request whose token fails is answered before the request body is read.

### Who am I

`GET /v1/whoami` (protocol 1.8) answers `{ principal: {id, kind} | null, scopes, paths, expires }` for the
token it was sent with, and on an open server `{ principal: null, scopes: ["read","write","land:*"],
paths: [], expires: null }`. `gw whoami` prints it. It lets `gw login` check a token before it stores it.

### Attribution

On a closed server, the changesets that `CreateChangeset` and `CreateChain` make carry the metadata key
`principal` set to the token's principal id, so `gw show` and `gw log` can say who made a change whatever
`author` says. A request that sets the key itself is refused as `InvalidArgument`. `Rebase`, `Land`
and `Revert` do not stamp: a rebased changeset keeps its original, and the principal of whoever
landed it is not recorded in this phase. See [Open questions](#open-questions).

### The client

- **Where a token comes from.** `GRAFTWOOD_TOKEN`, else the credentials file. `gw login [--server URL]`
  reads one token from standard input (never from an argument, so it is not in the process list or the
  shell's history), asks the server `whoami`, and stores it. `gw logout` removes it. `gw whoami` asks the server.
- **The credentials file** is `$XDG_CONFIG_HOME/graftwood/credentials`, or `~/.config/graftwood/credentials`:
  JSON, mode `0600`, token by remote: a server's URL, with its path. A token stored for `https://host` is sent
  to every repository on that host, one for `https://host/acme/demo` to that repository, the longest match first and
  by whole path components (`demo` is not `demo2`). `gw` refuses a file others can read.
- **Where a token is sent.** Only to the origin (scheme, host, port, or the socket path) it is stored for.
  `GRAFTWOOD_TOKEN` is sent only when the remote came from `--server` or `GRAFTWOOD_SERVER`, never when
  it came from a working copy's `.gw/config`, so a copied working copy cannot make `gw` send a
  token to a host the working copy names. A credentials-file token is sent to the remotes under its key, whatever
  names that origin.
- **What the user sees.** A `401` reads `the server did not accept the token; run gw login, or set
  GRAFTWOOD_TOKEN`; a `403` says what was needed. Both are `Error::Server` with the code, so `--json`
  and the skill's recovery rules apply.

### Tiers

- **The daemon** forwards the `Authorization` header of the request it is serving to the server, and
  holds no credential. What it has cached it serves to its user without asking the server, as the
  [network security spec](graftwood-network-security.md) accepts for its single-user trust domain: a user
  with a read-only token and a daemon can read what that daemon's other clients fetched. Jobs that
  hold tokens of different rights should not share a daemon, which that spec already says.
- **The cache** reads from its upstream with the token in `--upstream-token-file`
  (`GRAFTWOOD_CACHE_UPSTREAM_TOKEN_FILE`), a token with `read` only, sent only to the upstream. It serves
  objects to its clients without a token: **a cache is inside the trust boundary**, and whoever can reach
  it can read every object it holds. Run caches where only your clients can connect.

### What this does not protect

A stolen token is the repository to the extent of its scopes until it expires or is revoked. The server
cannot tell a stolen token from its owner. A compromised server, a compromised machine running `gw`
(which holds the credentials file and the working copy), and anyone on the path of an unencrypted
connection are outside it, as in the [network security spec](graftwood-network-security.md).

## Acceptance criteria

- On a closed server every route but `/healthz` and `/v1/version` answers `401` without a valid token, for
  each of: no header, a wrong scheme, a malformed token, an unknown token, an expired token, a revoked one.
- A route-by-scope table test: for every route and every scope combination, the answer is `403` exactly when
  the rule table says so, and a model written from the rules agrees with the server on random tokens.
- A path-limited token creates changesets under its prefixes, is refused outside them (including the
  sibling-name case), and cannot rebase, revert, or land.
- `land:main` lands on `main` and not on `release/1`; `release/*` lands on `release/1/2` and not on `main`.
- A token revoked in the file is refused within two seconds; a token created in it is accepted within two
  seconds; a corrupted file keeps the old set.
- A server refuses to start on a missing, unparseable, or world-readable tokens file.
- No response, log line, error, or changeset contains a token; the file contains no token.
- A client's token reaches only its own origin: not a `.gw/config` remote, not a redirect.
- `gw login` stores a token that `whoami` accepts and refuses one it does not; `gw whoami` and `gw logout` work.
- `principal` is set on created changesets and cannot be set by a client.
- A daemon forwards the header; a cache's token reaches only its upstream.
- An open server is unchanged: every existing test passes without a token.

## Open questions

- **Recording who landed.** A `Land` could stamp `landed-by` on the changeset it creates when the rebase makes
  one, and the ref's log could name the principal that moved it. Not decided; the change would touch the
  rebase metadata and the ref model.
- **A product that issues tokens.** It can write the tokens file, which the server rereads every second, or
  call a management route. Writing the file keeps the server small; a route needs its own authority. Left
  to the hosting spec.
- **Tokens in a credential store.** The first version keeps them in a `0600` file. The operating system's
  credential stores are a later option.
- **Per-token rate limits.** Wait on a decision about what a limit protects.
