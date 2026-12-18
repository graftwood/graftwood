# Running graftwood-server

```
graftwood-server [--config FILE] [serve | health | check-config]
```

`serve` (the default) runs the server. `derive` maintains derived data (see below). `health` asks a running server's health endpoint whether it is well and exits 0 if so, which is what a container health check should run. `check-config` validates the configuration and exits. `GRAFTWOOD_CONFIG` can name the file instead of `--config`.

Exit codes: 0 success, 1 a runtime failure (a port in use, a database that cannot be opened), 2 a usage or configuration error. SIGTERM and SIGINT start a graceful shutdown: the server stops accepting, answers requests already running, closes idle connections, waits up to `limits.shutdown_grace_secs`, removes its socket file, and exits 0.

## Configuration file

TOML. Unknown keys are errors, so a misspelt setting is noticed. The file holds no secrets.

```toml
[listen]
tcp  = "127.0.0.1:7878"            # host:port, an IP address (not a name)
unix = "/run/graftwood/server.sock" # created owner-only (0600)
allow_insecure = false              # see "Exposure" below

[tls]                               # applies to listen.tcp
cert = "/etc/graftwood/cert.pem"    # PEM certificate chain
key  = "/etc/graftwood/key.pem"     # PEM private key

[storage]
database = "/var/lib/graftwood/meta.db"   # SQLite: log, refs, trees

[storage.blobs]
kind = "fs"                         # blobs as files
path = "/var/lib/graftwood/blobs"

# or, instead:
# [storage.blobs]
# kind = "s3"
# endpoint = "https://s3.eu-west-1.amazonaws.com"
# bucket = "graftwood"
# region = "eu-west-1"
# path_style = false                # true for most self-hosted services
# key_prefix = ""                   # share one bucket between stores

[limits]                            # every value shown is the default
max_connections = 1024
handshake_timeout_secs = 10
idle_timeout_secs = 300
stall_timeout_secs = 60
shutdown_grace_secs = 30
shutdown_delay_secs = 0             # report not ready this long before closing
slow_request_ms = 1000              # slower requests are logged at warn and counted
max_blocking_threads = 512          # also the most requests in flight
max_blob_bytes = 268435456

[log]
level = "info"                      # or a filter: "info,graftwood_server::net=debug"
format = "text"                     # or "json"

[health]
listen = "127.0.0.1:7879"           # /livez, /readyz, /healthz; off when unset

[derived]
eager = ["skip-list", "path-index"] # types computed as changesets arrive (the default)
```

At least one of `listen.tcp` and `listen.unix`, `storage.database` and `storage.blobs` are required.

## Environment

Secrets come only from the environment:

| Variable | Meaning |
|---|---|
| `GRAFTWOOD_TOKEN` | If set, clients must present this one shared token (the hello's credentials). Prefer `auth.tokens` |
| `GRAFTWOOD_S3_ACCESS_KEY`, `GRAFTWOOD_S3_SECRET_KEY` | Required for S3 storage |
| `GRAFTWOOD_S3_SESSION_TOKEN` | Optional, for temporary credentials |

These override the file, so a container needs no file at all:

| Variable | Setting |
|---|---|
| `GRAFTWOOD_LISTEN_TCP` | `listen.tcp` |
| `GRAFTWOOD_LISTEN_UNIX` | `listen.unix` |
| `GRAFTWOOD_DATABASE` | `storage.database` |
| `GRAFTWOOD_BLOBS_PATH` | `storage.blobs` as a filesystem store |
| `GRAFTWOOD_HEALTH_LISTEN` | `health.listen` |
| `GRAFTWOOD_LOG`, `GRAFTWOOD_LOG_FORMAT` | `log.level`, `log.format` |

Empty values are ignored. Secrets are never logged or printed.

## Exposure

The server refuses to start with a TCP address that is not loopback unless the connection is protected by both TLS (`[tls]`) and a token (`GRAFTWOOD_TOKEN` or `auth.tokens`), or `listen.allow_insecure = true` says the risk is accepted (for example behind a trusted network or a TLS-terminating proxy). A token is all-or-nothing access to every repository on the server until permissions exist (task 7.2).

## Health

On `health.listen`, `GET /livez` answers 200 whenever the process runs (restart on failure of this one), and `GET /readyz` (also `/healthz`) answers 200 `ok` when the server can read its metadata store and is not draining, and 503 when it cannot or is (stop sending work on this one). Anything else is 404 or 405. On a shutdown signal the server turns not ready at once and keeps serving for `limits.shutdown_delay_secs` (default 0) so a load balancer can stop sending work before the listeners close; then the grace period for running requests applies as before. The response never carries internal details.

## Threads

Every request runs on the blocking thread pool, and a long poll for ref updates holds one thread for its wait. `limits.max_blocking_threads` is therefore the real concurrency limit. `limits.max_connections` bounds how many clients may be connected, most of which are usually idle.

## Derived data

Skip lists, the path index, blame and copy detection are derived from changesets and stored beside them (ADR 0023). Queries are always correct, and are fast where the derived data exists. `derived.eager` lists the types computed as each changeset is created: `skip-list` and `path-index` by default, which are cheap and make ancestry, merge-base and path-history queries fast. `blame` and `copies` read file contents, so they are off unless listed, and are computed on demand otherwise.

For data that is missing (a repository that predates a type, or a type newly enabled) or wrong (after a bug fix to a type), maintain it directly in the stores:

```
graftwood-server --config FILE derive backfill  KIND REPO [--batch N]
graftwood-server --config FILE derive verify    KIND REPO [--batch N]
graftwood-server --config FILE derive recompute KIND REPO [--batch N]
```

`KIND` is `skip-list`, `path-index`, `blame` or `copies`. `backfill` computes what is missing, `verify` checks stored values against a fresh computation and exits 1 if any is missing or wrong (it changes nothing), and `recompute` replaces everything. Each works through the repository in log order in batches, reports progress on stderr, and can be stopped and run again. A changeset's stored value is checked against its parents' stored values, so one damaged value is reported along with its direct children.

## Identities and tokens

Give each person, CI job, agent and tier its own token, so the logs say who did what and one can be revoked alone (ADR 0047).

```toml
[auth]
tokens = "/etc/graftwood/tokens"   # a file of hashed tokens; holds no secret
```

```
graftwood-server --config server.toml token new alice --kind person
graftwood-server --config server.toml token new ci-nightly --kind job --days 30
graftwood-server --config server.toml token new cache-eu --kind service
```

Each command prints the token once (`gwt_` and 64 hex digits) and adds a line to the file: the token's hash, its kind, its name and an optional `expires=` time. Give the token to its holder as `GW_TOKEN` (or `token_file`), or as `GRAFTWOOD_UPSTREAM_TOKEN` for a cache or daemon. To revoke one, delete its line: the server notices within a second and refuses it on new connections (a connection already open lasts until it ends or idles out). A change to the file that does not parse is logged and ignored, and a bad file at startup stops the server. `auth.tokens` and `GRAFTWOOD_TOKEN` cannot be used together.

## Permissions

By default an authenticated caller may do everything. A policy file narrows that to per-directory rules (ADR 0048):

```toml
[auth]
tokens = "/etc/graftwood/tokens"
policy = "/etc/graftwood/policy.toml"   # needs auth.tokens or GRAFTWOOD_TOKEN
```

```toml
[groups]
payments = ["person:alice", "person:bob"]
robots   = ["job:ci-*", "agent:*"]          # a name may end in * to match a prefix

[[rule]]                  # everyone who signed in may read the repository ...
who   = ["*"]
allow = ["read"]

[[rule]]                  # ... but only the team writes payments ...
repo  = "monorepo"        # a repository, or "*" (the default)
path  = "services/payments"   # a directory; empty (the default) is the whole repository
who   = ["group:payments"]
allow = ["read", "write"]

[[rule]]                  # ... and nobody reads its secrets (a deeper rule wins)
repo  = "monorepo"
path  = "services/payments/secrets"
who   = ["*"]
deny  = ["read"]

[[rule]]                  # caches read everything, to serve it to those who may see it
who   = ["kind:service"]
allow = ["read"]

[[rule]]
repo  = "monorepo"
who   = ["person:root"]
allow = ["admin"]         # moving and deleting refs directly
```

- **Who** is `*` (anyone who signed in), `anonymous`, `kind:job` (a kind), `person:alice`, `job:ci-*` (a name prefix) or `group:payments`. A name is what `token new` was given.
- **Which rule decides.** For a path, the rule on the deepest directory that covers it and mentions the permission. On one directory a `deny` beats an `allow`. No rule means no. `read`, `write` and `admin` are independent.
- **What is checked.** Reading files, trees and changesets by ID, and the queries that name paths (blame, path history), need `read`; diffs, searches, history and copy lists leave out what the caller may not read. Creating a changeset needs `write` on every path it changes; landing, rebasing and reverting need `write` on what they apply; merging needs read and write on the whole repository; moving or deleting a ref directly, and creating one by landing, need `admin`. A caller refused anything gets `Forbidden`.
- **What is not hidden.** Anyone who may read a file may list the directories above it, so they see the names (and hashes) of their neighbours, but not the contents. A changeset is readable only if every path it changes is, so someone with partial access sees only some of the history.
- **A client's local cache is its user's.** What `gw` has fetched is kept under the operating-system user's home and readable by that user, like any file they own; the permission policy decides what the server and the tiers hand out, not what a user may do with what they already have. Give each person or job identity its own operating-system user, or its own `GW_CACHE_DIR`.
- **The policy reloads** when its file changes, for connections already open too. A broken edit is logged and ignored; a broken file at startup stops the server.
- **Data from before permissions** needs `graftwood-server permissions reindex REPO` once, so trees and blobs can be checked by ID for callers who cannot read the whole repository. Callers who can read everything never need it.

## Telling CI that a ref moved (webhooks)

```toml
[events]
dir = "/var/lib/graftwood/events"      # where each webhook keeps its position

[[events.webhook]]
name       = "ci-main"                 # keep it stable: it names the webhook's state
repo       = "monorepo"
url        = "https://ci.example.com/hooks/graftwood"
refs       = ["main", "release/*"]     # all refs if empty
secret_env = "CI_HOOK_SECRET"          # the variable holding the signing secret
paths      = false                     # true lists the changed paths in the payload
start      = "now"                     # "beginning" for a webhook that has never run
```

Each ref update that matches is sent as a POST with a JSON body (`event`, `repo`, `ref`, `seq`, `old`, `new` and the new tip's `changeset` summary) and the headers `X-Graftwood-Event`, `X-Graftwood-Delivery` (the same on every retry) and `X-Graftwood-Signature: sha256=...`, an HMAC-SHA256 of the body under the secret. Answer 2xx to accept it. Anything else, or no answer, is retried with a growing pause, and later updates wait, so the order holds. After `give_up_after_secs` (a day by default) an update that still fails is appended to `<name>.dead` in the events directory and delivery goes on. The position is `<name>.state`; deleting it makes the webhook start again as if new. Deliveries are at least once: use `X-Graftwood-Delivery` to ignore repeats. Run webhooks on one server instance, or every instance delivers every update. Webhooks bypass the permission policy; give `paths = true` only to receivers allowed to see the paths. See ADR 0050 and `docs/ci.md`.

## Gating release refs

```toml
[[gate]]
refs       = ["release/*"]                  # all refs if empty; `main` is not gated unless listed
url        = "https://ci.example.com/gate"
secret_env = "GATE_SECRET"                  # signs the question, as for webhooks
fail_open  = false                          # true lets moves through when the gate cannot be asked
timeout_secs = 10
```

Before a covered ref is moved or deleted (directly, or by landing on it) the server POSTs `{"event": "ref.gate", "repo", "ref", "old", "new"}` with the `X-Graftwood-Signature` header. Answer 2xx to allow it, or 403 (409, 422) with a reason in the body to refuse: the caller gets `Forbidden` and the reason. Any other answer, or none, holds the move (`Unavailable`, safe to retry). A move that has already happened is not asked about again. `limits.max_land_attempts` (default 64) is how many lost races one landing absorbs before reporting contention. See ADR 0051.

## Backup and restore

```
graftwood-server --config server.toml backup DEST [--metadata-only]
graftwood-server --config server.toml restore SRC [--force] [--quick]
```

`backup` writes a consistent snapshot of the database and every blob into `DEST` without stopping the server, and repeating it copies only new blobs. `restore` puts a backup where the configuration says, refuses to overwrite (or moves aside with `--force`), and verifies every repository before it says it is done. See `docs/operations.md` for the schedule, the recovery steps and the rehearsal, and ADR 0057.

## Integrity check

```
graftwood-server --config server.toml fsck REPO [--blobs] [--recompute]
```

Checks one repository without changing it (ADR 0056): every changeset, tree and blob hashes to its ID, parents and the ancestry index agree, every ref and every value a ref has had names a changeset that exists, and every tree and blob in use is present. Every problem is printed, then a summary; the exit code is 0 when clean and 1 otherwise. `--blobs` reads every blob and checks its content (slow, reads the whole store); `--recompute` rebuilds each root tree from the changes and compares it with the cached one. Safe on a running server. Run it after a restore (`docs/operations.md`) and on a schedule. It does not repair: restore from backup, or `derive recompute` for derived data.

## Garbage collection

```
graftwood-server --config server.toml gc REPO [--dry-run] [--unlanded-days N] [--grace-hours N]
```

Removes what nothing refers to (ADR 0055): changesets that were created and never landed once they are older than `gc.unlanded_retention_days` (default 14) and nothing younger builds on them, and the trees, blobs and derived data that only they used, plus blobs uploaded and never used. Landed history is never removed, including history of deleted release branches. It is safe while the server serves: anything written within `gc.grace_hours` (default 24, longer than a run) is kept. Run it from cron, `--dry-run` first. If anything is inconsistent (a ref naming a missing changeset, a tree missing) it stops before deleting. The S3 blob store cannot list blobs yet, so there only changesets and trees are collected and blobs are left to the bucket's lifecycle rules.

```toml
[gc]
unlanded_retention_days = 14
grace_hours = 24
max_marked = 10000000      # stop, deleting nothing, past this many live trees and blobs (~400 MB)
```

## Rate limits and quotas

Off by default. Set any of these to limit each caller (identity), the same way on the server, cache and daemon (ADR 0054):

```toml
[quota]
requests_per_sec = 200          # sustained, per identity; Ping is never counted
request_burst = 400             # default: twice the rate
upload_bytes_per_sec = 52428800 # blob bytes uploaded per second, per identity
upload_burst_bytes = 104857600
max_connections = 32            # open at once, per identity

[[quota.override]]              # replace some numbers for one identity
who = "service:cache"           # kind:name, as in the token file
unlimited = true

[[quota.override]]
who = "job:nightly"
requests_per_sec = 20
```

An over-limit caller gets `RateLimited` with how long to wait; clients treat it as retryable and `gw` exits 4. Give each job its own token to give it its own allowance, and make the identities your tiers use upstream `unlimited` or generous, since one cache speaks for many clients. Limits apply per process: behind a load balancer each server allows the configured rate. `graftwood_rate_limited_total` counts refusals.

## Metrics and tracing

`GET /metrics` on `health.listen` serves the Prometheus text format, the same series from the server, the cache and the daemon (ADR 0053): `graftwood_wire_requests_total`, `graftwood_wire_request_errors_total`, `graftwood_wire_errors_total` (by error code), the latency histogram `graftwood_wire_request_seconds`, connection counts, `graftwood_auth_failures_total` and `graftwood_slow_requests_total`, each with a `tier` label and operations by name. The cache and daemon add their hit-rate series (`docs/tiers.md`).

Every request is logged inside a span `request{peer, who, op, id}`: `debug` when it finishes, `warn` when slower than `limits.slow_request_ms`, `error` when it fails internally. Use `log.format = "json"` to ship the fields to a log system. Request bodies are never logged.
