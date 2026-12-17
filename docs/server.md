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
max_blocking_threads = 512          # also the most requests in flight
max_blob_bytes = 268435456

[log]
level = "info"                      # or a filter: "info,graftwood_server::net=debug"
format = "text"                     # or "json"

[health]
listen = "127.0.0.1:7879"           # GET /healthz; off when unset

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

`GET /healthz` on `health.listen` answers 200 `ok` when the server can read its metadata store, 503 when it cannot or is shutting down, and 404 or 405 for anything else. The response never carries internal details.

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
