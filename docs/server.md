# Running graftwood-server

```
graftwood-server [--config FILE] [serve | health | check-config]
```

`serve` (the default) runs the server. `health` asks a running server's health endpoint whether it is well and exits 0 if so, which is what a container health check should run. `check-config` validates the configuration and exits. `GRAFTWOOD_CONFIG` can name the file instead of `--config`.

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
```

At least one of `listen.tcp` and `listen.unix`, `storage.database` and `storage.blobs` are required.

## Environment

Secrets come only from the environment:

| Variable | Meaning |
|---|---|
| `GRAFTWOOD_TOKEN` | If set, clients must present this token (the hello's credentials) |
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

The server refuses to start with a TCP address that is not loopback unless the connection is protected by both TLS (`[tls]`) and a token (`GRAFTWOOD_TOKEN`), or `listen.allow_insecure = true` says the risk is accepted (for example behind a trusted network or a TLS-terminating proxy). Until real identities and permissions exist (tasks 7.1 and 7.2), a token is all-or-nothing access to every repository on the server.

## Health

`GET /healthz` on `health.listen` answers 200 `ok` when the server can read its metadata store, 503 when it cannot or is shutting down, and 404 or 405 for anything else. The response never carries internal details.

## Threads

Every request runs on the blocking thread pool, and a long poll for ref updates holds one thread for its wait. `limits.max_blocking_threads` is therefore the real concurrency limit. `limits.max_connections` bounds how many clients may be connected, most of which are usually idle.
