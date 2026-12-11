# Graftwood hosting

- **Status:** Draft
- **Owner:** Maintainers
- **Parent spec:**
  [`graftwood-architecture.md`](graftwood-architecture.md)
- **Builds on:** [`graftwood-access-control.md`](graftwood-access-control.md), which delivers the server's
  token check this spec's gateway would otherwise supply, [`graftwood-api.md`](graftwood-api.md), whose operations and
  [access control](graftwood-api.md#access-control) this spec makes real, and
  [`graftwood-persistence.md`](graftwood-persistence.md), whose log and refs it extends
- **Plan:** to be written once this spec is accepted, in
  `docs/plans/graftwood-hosting.md`
- **Phase:** not yet in the delivery phases; see [Open questions](#open-questions)

This spec covers what a hosted product around Graftwood, in the manner of GitHub,
GitLab, or Bitbucket, needs from Graftwood and how the two talk: who a caller is, what
they may do, how the product learns that something happened, and how it acts on behalf
of a user. It adds identity to the server's requests, a durable event stream, and a
rule for who may move a protected ref. It does **not** specify the product itself.

## Problem

Today the server trusts every caller. It has no authentication, so it listens on
loopback by default and the packages do not start it. The API spec says the server "receives
an authenticated principal from its transport" and leaves it there. A changeset's
`author` is a free-form string the client chooses. The server has a single
repository (`The repository every request shares`), and it has no way to tell anyone
that a ref moved: a product that wants to run CI on a landing, show an activity feed,
or gate a merge on approval must poll `ResolveRef` for every ref it cares about.

A product built on this has three needs the system cannot meet:

1. **Know who is acting**, so permissions, audit, and attribution mean something.
2. **Hear about changes** without polling, reliably, and without losing an event when
   it is down.
3. **Act as a user** (the merge button) without handing every user the power to move
   a protected ref directly.

## Goals

- **Authenticate at the edge, enforce at the server.** A gateway establishes who the
  caller is; the server applies the rules, so a request that bypasses the product's
  code still meets them.
- **One identity model for people, agents, and machines**, with tokens that carry a
  scope and an expiry and can be revoked.
- **A durable, ordered event stream** of what changed, written in the same
  transaction as the change, that a product reads at its own pace and resumes from a
  cursor.
- **Review gating that the server enforces.** A protected ref moves only through a
  principal the product controls, so "this needs an approval" is a property of the
  system, not a convention.
- **No new behavior in the daemon or `gw` beyond carrying a credential.** They stay
  untrusted by the server.
- **Keep the data model.** Changesets and ids do not change.

## Non-goals

- **The product.** Users, organizations, repositories as billable things, pull
  requests and their review UI, comments, notifications, billing, search, and CI
  runners. They are the product's, and live in its database.
- **Single sign-on, organization membership, and password handling.** The product
  establishes identity and issues tokens; Graftwood checks them.
- **Webhook delivery.** The product turns events into webhooks; the server makes no
  outbound requests.
- **Read access control by content.** A blob may appear under many paths. See
  [Open questions](#open-questions).
- **A git server, and changes to `gw git`.** Export already lets a hosted repository
  be mirrored to any git host.
- **Choosing a transport framing**, which remains the architecture spec's question.
- **SSH as a transport.** An `ssh://` remote, with the server run behind `sshd`,
  is deferred. It needs a stdio mode in the server, and the daemon and the cache
  are built around HTTP, so it would either skip the daemon's object store or make
  the daemon dial SSH. SSH keys are supported as a way to log in; see
  [Logging in with an SSH key](#logging-in-with-an-ssh-key).

## Proposed behavior

### The parts

```text
 gw ──▶ daemon ──▶ ┌─────────┐   principal   ┌──────────────────┐
 web app ────────▶ │ gateway │ ────────────▶ │ graftwood-server │ (one per repository)
 product ────────▶ └─────────┘               └────────┬─────────┘
    ▲                                                 │ events
    └──────────────── ListEvents (pulled) ◀───────────┘
```

- The **gateway** terminates TLS, checks a credential, applies rate limits, finds the
  server that holds the named repository, and passes the request on with the
  authenticated principal. It is a separate process from the server (see [Open
  questions](#open-questions)); it can be the product's own edge.
- The **server** is the data plane: the repository, the rules, the event log. It
  trusts the principal only from the gateway, over a link the gateway authenticates:
  a Unix socket or loopback inside one trust boundary, or mutual TLS supplied outside
  the server, by a sidecar or a service mesh. The server itself speaks no TLS (see
  [network tiers](graftwood-network-tiers.md#transport)).
- The **product** is the control plane. It issues credentials, owns users and reviews,
  reads events, and acts through the same API as anyone else.
- The **daemon** forwards the credential it is given and holds no authority. It runs
  on machines the user controls, so nothing it says is believed beyond the token.

### Principals and credentials

A **principal** is `{ id, kind, on_behalf_of? }`, where `kind` is `user`, `agent`, or
`service`. A `service` principal (the product's merge button) may carry `on_behalf_of`,
the user it is acting for, recorded wherever the principal is.

A credential is an opaque bearer token sent as `Authorization: Bearer …`, issued by
the product, checked by the gateway, and carrying:

| Field | Meaning |
| --- | --- |
| `principal` | who it names |
| `repositories` | the repositories it may reach |
| `scopes` | `read`, `write` (create changesets and rebase), and `land:<ref pattern>` (move a ref) |
| `paths` | optional path prefixes it may change, narrowing the repository's rules |
| `expires` | a time after which it is refused |

Tokens are never put in URLs or logs, are shown once when issued, and are stored by the
product only as a hash. `gw login` obtains a user token by the device-authorization
flow (the product shows a code, the user approves in a browser) and `gw` keeps it in
the operating system's credential store, never in `.gw/`. A token is stored against
the origin (scheme, host, port) of the gateway that issued it and sent only to that
origin, so a working copy whose remote is changed, or copied from elsewhere, cannot
make `gw` send a token to a host it was not issued for. An agent is given a narrowly
scoped, short-lived token by whoever launches it.

### Logging in with an SSH key

A person who has an SSH key for a git host should not need a password or a token
pasted into a terminal. A key is a way to get the token above, not another kind of
credential: the product checks a signature and issues the usual short-lived, scoped
token, and everything after that is as described. The server never sees a key.

**Registered keys.** A person registers public keys with the product, as with a git
host. A public key belongs to exactly one owner at a time.

| Kind | Belongs to | Reaches | Default scopes |
| --- | --- | --- | --- |
| user key | a user | whatever that user may | what the login asks for, up to the user's grants |
| deploy key | one repository | that repository only | `read`; `write` only if given when registered |

A deploy key is for a machine that has no user, such as a CI job, and acts as a
`service` principal. Accepted key types are Ed25519, ECDSA, the `sk-` security-key
types, and RSA of at least 3072 bits. DSA is refused at registration.

**The login.** `gw login --ssh` runs a challenge and a signature, between `gw` and
the product's gateway.

1. `gw` names the public key it will use, taken from `ssh-agent` or a `.pub` file,
   and asks for a challenge. The gateway answers with a random nonce, valid for
   one use and sixty seconds, measured by the gateway's clock alone, and its own
   origin as the audience. It answers the same way for any key, registered or not.
2. `gw` has the key sign a message made of the nonce, the audience, the key's
   fingerprint, and the scopes and repositories it asks for, in the OpenSSH signature format with a
   fixed namespace, `graftwood-login`. The namespace means a signature made for
   anything else, such as a git commit, can never be used here, and the reverse.
3. `gw` sends the signature. The gateway verifies it against the registered key,
   checks the nonce, the audience, and the clock, and issues a token for the
   requested scopes **intersected with what the key's owner may do**, valid for an
   hour by default and shorter for a deploy key. The token records the key that
   earned it.

`gw` never reads a private key. It asks for the signature from `ssh-agent`, which
also covers a passphrase and a hardware key, or from `ssh-keygen -Y sign`. Which
of the two is a decision for the plan.

**Rules the gateway keeps**

- A nonce is accepted once. A replayed signature, or one made for another audience
  or after the sixty seconds, is refused.
- An unregistered key and a bad signature get the same answer, in the same time, so
  a login cannot be used to find out which keys are registered. That starts at the
  challenge, which is issued for any key, since an answer that differed there would
  reveal the same thing.
- RSA signatures must be `rsa-sha2-256` or `rsa-sha2-512`; the SHA-1 `ssh-rsa`
  signature is refused.
- A token a key earns carries `read`, `write`, and `land:` on refs that are not
  protected, within the owner's grants. It never carries `admin`, `events`, or
  `land:` on a protected ref, and a deploy key is no exception: a key that could
  land on `main` would bypass the review gate. The product's own `service`
  credentials are not obtained by a key login.
- A security-key signature must carry the user-presence flag. A key registered as
  requiring verification must carry that flag too.
- Failed logins and challenge requests are rate limited by key and by source
  address, and the outstanding challenges are capped per source, so unauthenticated
  requests cannot make the gateway hold state without limit.
- `gw login` refuses a gateway that is not `https://`, unless it is on loopback.
- Deleting a key stops new logins at once and revokes every token the key earned,
  since each token records its key. A token already issued otherwise lasts until it
  expires, as any token does. Revoking tokens needs the gateway to check each token
  as it is used, or to consult a revocation list; if the token-format question below
  is answered with signed tokens and no list, deleting a key stops new logins and
  nothing else until the tokens expire.

**Re-login.** A token that expires is renewed by logging in again, which an agent
that holds the key does without a prompt. A key that needs a touch prompts every
time. That settles the refresh question below for SSH logins: there is no refresh
token to store, only the key.

**CI.** A deploy key on a runner is a secret on disk, so a CI platform that can
issue short-lived tokens of its own should do that instead. For one that cannot,
`gw login --ssh --identity FILE` signs with a key file through `ssh-keygen`, and
`gw` still does not read the file.

An agent forwarded to another host lets that host ask for signatures, and so log in
as the user while it is forwarded. The audience and the nonce stop a signature
being reused elsewhere, not the forwarded host using it itself. The documentation
for a hosted deployment says so.

### What the server checks

The server applies, to the principal the gateway names:

- **Write rules.** The API spec's path-prefix rules: `CreateChangeset`, `Rebase`,
  `Revert`, and `Land` fail with `PermissionDenied { path }` when a changed path is not
  allowed. A token's `paths` can only narrow what the rules give.
- **Ref rules.** `UpdateRef` and `Land` are checked against `land:<pattern>`. A
  **protected ref**, one the repository's rules mark `protected`, can be moved only by a
  principal with `land:` on it, and the product gives that scope to its own `service`
  principal and to no user token. This is how a review gate is enforced: the product
  decides when a changeset has the approvals it needs and then calls `Land`, and a user
  who calls `Land` or `UpdateRef` on `main` directly is refused.
- **The rules themselves** are a versioned document, `PutAccessRules` and
  `GetAccessRules`, replaced whole under a compare-and-swap on its version and
  writable only by a principal with `admin`, which only the product's `service`
  principal holds and no user token or key login can be given. The server holds them
  in its store; the product edits them as settings change. A replacement is an event,
  so removing a ref's `protected` mark is visible and attributable, and since only
  `admin` can do it, a protected ref cannot be unprotected and moved by anyone who
  could not already land on it.

Attribution: `author` stays the free-form string the data model defines, so a client can
say which human an agent worked for. The server adds metadata `graftwood.principal` to
every changeset it creates or lands, set from the authenticated principal and never
from the request, and it is the one an audit trusts. The server refuses a request
whose `metadata` has a key beginning `graftwood.`, so that one cannot be forged;
`review.*` and other keys stay the product's and the client's to set.

### Events

The server writes an **event** in the same transaction as the change it describes:

| Kind | When | Body |
| --- | --- | --- |
| `changeset.created` | `CreateChangeset`, `Rebase`, `Revert` created one | `id`, `parents`, `lsn`, `principal` |
| `ref.updated` | a ref moved by `UpdateRef` or `Land` | `name`, `old`, `new`, `version`, `via`, `principal`, and for `Land` how many changes others made |
| `ref.created`, `ref.deleted` | likewise | `name`, `target`, `principal` |
| `rules.updated` | `PutAccessRules` replaced the rules | `version`, `principal` |

An event holds ids, never content. Each has a `seq`, a gap-free increasing integer per
repository, which is the cursor. This needs one new table beside the log and the refs,
`events(seq, kind, body)`, because the refs table keeps only the current value and so
cannot say what moved or by whom.

```text
ListEvents { since: seq, limit?, kinds?, wait?: seconds }
  -> { events: [Event], next: seq }       // next == since when nothing is new
  or Gone { oldest: seq }                 // since is older than the retention
```

`ListEvents` needs the `events` scope, which only the product's `service` principal
holds. Events name principals, refs, and who moved what, and a `read` token must not
show a user what everyone else is doing.

`wait` holds the request open until an event arrives or the time passes, so a product
gets prompt delivery without an open stream. Delivery is **at least once and in order**:
a product that crashes resumes from the last `seq` it recorded and may see an event
twice, and `seq` is the key to make handling idempotent. Events are kept for a
configured time or size, and a reader that asks for `since` older than that gets `Gone`
and resynchronizes from `ListRefs` (following `next` to the end, since a page is bounded) and
`Log`, as the daemon does when its journal overflows.

The product turns events into what its users see: webhooks with their retries and
signatures, CI triggers, notifications, an activity feed. It keeps its own delivery
state. The server never calls out.

### The product acting on behalf of a user

The product calls the same API with a `service` token that has `land:` on the protected
refs. A merge button is: check approvals, then `Rebase` (to find out whether it is
mergeable, and to produce what will land) and `Land`, with `on_behalf_of` the user who
pressed it. A "mergeable?" badge is a `Rebase` that is read and not landed. A revert
button is `Revert` then `Land`. None of it needs a new server operation.

**Reviews belong to the product.** A pull request is a row that names a base ref, a head
changeset, its state, and its comments. Because changesets are immutable and content
addressed, a comment on a changeset and path stays attached to exactly what the reviewer
saw. When the author pushes another changeset or the head is rebased, the product
records the new head and keeps the old one as a revision. Review state may be mirrored
into changeset metadata under `review.*` for tools that read the log, but the server does
not read it and nothing is gated on it there.

### Many repositories

The server holds one repository, and its data directory is locked to one process. The
gateway therefore maps a repository name to a server, by path (`/<owner>/<repo>/v1/…`)
or by a host name, and the server sees only the repository's own API. One process per
repository is the simplest isolation and needs no change to the server; whether to host
many small repositories in one process is an [open question](#open-questions).

### The daemon, and what it may cache

The daemon forwards the token it is handed and treats the server's `Unauthenticated` and
`PermissionDenied` as it treats any error. It is per user (its socket directory is one
only that user can enter), so its object store holds only what that principal fetched.
A cache hit does not ask the server, so **revoking a token or a permission takes effect
for the objects already on the machine only when the store is cleared**, and for
everything else on the next request. The README for a hosted deployment says so, and the
daemon's store is already a cache that can be deleted at no cost to correctness.

### Credentials and the cache

Phase 10 adds a regional cache between daemons and the server (see
[network tiers](graftwood-network-tiers.md)). If every call went through it, as
strict tiering would have it, a compromised cache would see every caller's token,
and a token can write and land. So the cache is kept out of the credential path.

- **Only object reads go through a cache.** A daemon sends `GetObjects`
  to its cache, when it has one, and every other call, writes and
  mutable queries included, straight to the server. The cache never receives a
  user token, a `write` token, or a `land:` token. This amends the architecture's
  rule that a tier calls only the one above it: for object reads the daemon's next
  tier is the cache, and for everything else it is the server. Stampede protection
  for the rest is the server's own load shedding, which is enough because those
  calls are small.
- **The cache gets a narrower token.** The daemon exchanges the user's token at the
  gateway for a **read ticket**: scope `read`, one repository, valid for minutes
  (default ten). It sends the ticket to the cache, which checks it with the gateway
  as the server does and remembers a valid answer until the ticket expires. The
  ticket cannot be exchanged for anything, and the daemon renews it before it
  lapses.
- **What a compromised cache gets.** The object contents it already holds, and
  read tickets good for minutes on one repository. Not a write, not a land, not a
  refresh token, and nothing that outlives the ticket. A principal whose access is
  revoked can still read through a cache for at most the ticket's remaining
  lifetime: the gateway refuses a revoked ticket at once, and the cache's memory of a
  valid answer is the only reason it does not.
- **The cache holds no credential of its own.** On a miss it presents the caller's
  ticket to the server, so an upstream refusal is the caller's refusal, and a
  compromised cache has no standing access to anything. A cache serves one
  repository and refuses a ticket for another, because it keys objects by id alone
  and would otherwise answer a caller from a repository they cannot read.
- **Without a cache nothing changes.** A daemon with no cache sends everything to
  the server with the user's token, as above.

This makes the daemon take two URLs, the server as `--upstream` and the cache as
an optional `--cache`, where the phase 10 draft had the daemon point at the cache
alone. If this is accepted, that spec's `origin` field and `GET /v1/tier` route
are not needed, because a daemon's `--upstream` is again the server `gw` compares
against. The daemon's own cache of objects is unaffected, with the staleness
described in the previous section.

### Errors

New: `Unauthenticated` (no credential, or one that is expired, revoked, or unknown) and
`Gone { oldest }` (an event cursor older than the retention). `PermissionDenied` and
`Unavailable` are as the API spec has them. The gateway answers `429` with `Retry-After`
when a principal is rate limited, which the client library maps to `Unavailable`.

## Invariants and constraints

- **The server believes a principal only from the gateway.** A request that arrives on
  any other path is `Unauthenticated`, and no request header names a principal that the
  server accepts unverified.
- **Credentials never reach a log, a URL, an event, or a changeset.**
- **`gw` never reads a private key.** A login signature comes from `ssh-agent` or
  `ssh-keygen`, and is bound to one gateway, one nonce, and sixty seconds.
- **An event exists if and only if its change does.** The change and the event are one
  transaction, so no change is missed by a reader and none is announced that did not
  happen.
- **Events are ordered and gap-free per repository.** A reader that has applied every
  event through `seq` has seen everything through `seq`.
- **The server makes no outbound request.** Everything leaving is an answer to one that
  came in.
- **A protected ref moves only by `land:` on it.** There is no other way to move it,
  including a direct `UpdateRef`, and no administrator override without that scope.
- **A cache never holds a credential that can write.** The only thing a cache is
  sent is a read ticket, for one repository, which expires in minutes.
- **A protected ref stays protected.** Its mark is removed only by `admin`, which
  no user token and no key login carries, and the removal is an event.
- **The daemon and `gw` hold no authority.** A modified client gets the permissions of
  its token and no more.
- **Unauthenticated deployments are unchanged.** A server started without a gateway
  keeps its current behavior on loopback, and a build that does not enable hosting
  carries none of this.

## Acceptance criteria

Hosting is accepted when, with a gateway and a server over a real link:

- a request with no token, an expired token, or a revoked one is refused with
  `Unauthenticated` and changes nothing;
- a request that reaches the server without passing the gateway is refused;
- a user token with `write` but no `land:main` can create a changeset and is refused by
  `Land` and `UpdateRef` on `main`, and the product's `service` token can `Land` it;
- a token narrowed to `paths` cannot change a path outside them, even where the
  repository's rules would allow it;
- every changeset the server creates carries `graftwood.principal` equal to the caller,
  whatever `author` the request named;
- a landing, a created changeset, and a ref creation and deletion each produce exactly
  one event, in order, and a crash between the change and its event leaves neither;
- `ListEvents` resumed from a recorded `seq` returns the rest with no gap and no loss,
  returns `Gone` past the retention, and returns promptly when `wait` is set and an event
  arrives;
- the product, reading only `ListEvents` and the API, can run a merge from a pull
  request, including the lost-race retry, without a poll of any ref;
- `gw login` obtains a token with no secret on the command line or in `.gw/`, and the
  daemon forwards it;
- `gw login --ssh` with a key in an agent gets a token whose scopes are the ones asked
  for within the owner's grants, and a replayed signature, one for another audience, and
  one after its sixty seconds are each refused;
- an unregistered key and a bad signature are indistinguishable by answer and by timing;
- deleting a key refuses its next login and revokes the tokens it earned;
- a deploy key reaches one repository and cannot exceed the scopes it was given, and
  no token a key earns carries `admin`, `events`, or `land:` on a protected ref;
- a challenge for an unregistered key is indistinguishable from one for a
  registered key, and an `ssh-rsa` (SHA-1) signature is refused;
- a security-key signature without the user-presence flag is refused, and DSA and RSA
  under 3072 bits are refused at registration;
- a test that traces `gw login --ssh` against a test agent shows it opens no
  private-key file;
- a cache given a read ticket serves object reads, refuses one that is expired,
  revoked, or for another repository, and is never sent a request carrying a user,
  `write`, or `land:` token, shown by a test that records every request the cache
  receives;
- a cache refuses a ticket for another repository and, on a miss, presents the
  caller's ticket upstream and never a credential of its own;
- `ListEvents` with a `read` token, and `PutAccessRules` with a user token, are
  refused; a replacement of the rules is one `rules.updated` event; and a request
  with a `graftwood.principal` metadata key is refused;
- a token is sent only to the origin that issued it, shown by pointing a working
  copy at another host and observing that no token leaves;
- a hosted server is not reachable without credentials by any route the gateway
  exposes, shown by a test that tries every operation unauthenticated.

## Open questions

- **Where does this sit in the phases?** It is not network tiers (phase 10), though it
  shares the gateway. Before phase 10 lets a hosted product start; alongside it if the
  gateway is built once.
- **Is the gateway part of the server or separate?** Separate keeps the server small and
  lets the product bring its own edge, but needs the authenticated link above. The
  alternative is a server mode that verifies tokens itself, which means key distribution
  into every server.
- **Token format.** Opaque tokens checked by the product on each request are simple and
  revocable at once, and cost a call; signed tokens the gateway checks locally cost
  nothing per request and are revoked only when they expire or a list reaches it.
- **One process per repository, or many in one?** A hosted product with millions of
  small repositories cannot run a process each. A multi-repository server is a change to
  the server's state and to the data directory's lock.
- **Read access control.** Path reads can be filtered, but `GetObjects` is by id and a
  blob may live under a readable path and a forbidden one. Options are a per-repository
  read boundary only, a reachability check on every fetch, or chunked per-path blobs. This
  is on the "Later" list and a hosted product needs an answer before a private-path
  feature.
- **Event retention and size.** How long, and whether a large repository's event log
  needs its own store apart from SQLite.
- **Does `Rebase` record where a changeset came from?** A product that tracks a pull
  request's head across rebases is easier if the rebased changeset names its source in
  metadata. This is a check of what the rebase and landing spec already writes, and a
  small change if it does not.
- **Quotas and metering.** Billing by storage, requests, or seats can be derived from
  events and the stores' sizes, but who counts, and whether the server must refuse over
  quota, is the product's decision to bring.
- **Does the daemon refresh tokens?** A short-lived token that expires during a long
  `gw` session needs a refresh path in `gw` or the daemon. The device flow gives a
  refresh token; where it is kept is undecided.
- **How a read ticket is made.** An exchange at the gateway, as above, costs a call
  per daemon per ten minutes and revokes at once at the gateway. The alternative is a
  signed token the cache verifies locally with a public key, which costs no call and
  cannot be revoked before it expires, so the lifetime has to be short. Which one is
  the same trade as the [token format](#open-questions) question, and should be
  answered with it.
- **Whether a cache needs a ticket at all.** A cache that serves only objects, which
  are verified and keyed by a hash, could be open to anyone who has an id. That leaves
  the membership oracle and the cost of serving strangers, and removes a ticket
  exchange. A hosted deployment should not run one open, but a private network might.
- **The agent protocol or `ssh-keygen`.** Speaking the agent protocol directly means no
  subprocess and a small implementation. `ssh-keygen -Y sign` is a documented
  interface that already handles agents, passphrases, and hardware keys, and costs a
  dependency on the OpenSSH tools being installed. The second is the safer default.
- **SSH certificates.** A CA-signed user certificate would let an organization log in
  with its existing SSH CA and no registered keys. It is left out here; the signature
  check is the same, and trusting a CA is a larger decision.
