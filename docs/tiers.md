# Running the cache and the daemon

`graftwood-cache` and `graftwood-daemon` are one program with two roles (ADRs 0042 to 0046). Both serve immutable object reads (trees, blobs, changesets, root trees) with the same bytes as the server, remember what they have been asked for, and ask the one tier above only for what they lack. A cache's upstream is a server, a daemon's is a cache; anything else is refused on every connection. You do not have to run all three: see [`deployment.md`](deployment.md) for what to run at which size.

```
graftwood-cache  [--config FILE] [serve | health | check-config]
graftwood-daemon [--config FILE] [serve | health | check-config]
```

Exit codes: 0 success, 1 a runtime failure, 2 a usage or configuration error. `SIGTERM` or `SIGINT` drains connections and stops (a daemon writes its snapshot a last time).

## Configuration (TOML, overridden by the environment)

```toml
[listen]
tcp = "127.0.0.1:7879"        # GRAFTWOOD_LISTEN_TCP; non-loopback needs [tls] and a token, or allow_insecure
unix = "/run/graftwood/daemon.sock"   # GRAFTWOOD_LISTEN_UNIX
[tls]
cert = "cert.pem"
key = "key.pem"
[upstream]
address = "10.0.0.5:7878"     # GRAFTWOOD_UPSTREAM, host:port, tls://host:port or unix:/path
ca = "ca.pem"                 # required for tls://
max_connections = 16          # the most concurrent requests this tier sends upstream
max_in_flight = 256           # fetches under way at once; more are refused as unavailable
attempts = 3
timeout_secs = 30
[store]
memory_mb = 1024              # cache: all objects. daemon: changesets and root trees
absent_ttl_secs = 5           # how long "no such object" is believed
dir = "/var/cache/graftwood"  # daemon only (GRAFTWOOD_STORE_DIR): trees and blobs on disk
disk_mb = 10240               # daemon only
[warm]                        # daemon only
enabled = true
snapshot = "/var/cache/graftwood/snapshot"   # default: <store.dir>/snapshot
refresh_secs = 300
roots = 8
blob_mb = 256
[health]
listen = "127.0.0.1:7890"     # GRAFTWOOD_HEALTH_LISTEN: GET /livez, /readyz (or /healthz) and /metrics
[limits]
max_connections = 4096
idle_timeout_secs = 300
shutdown_grace_secs = 30
shutdown_delay_secs = 0            # not ready this long before closing
slow_request_ms = 1000
[log]
format = "text"               # or "json"
```

Secrets are only in the environment: `GRAFTWOOD_TOKEN` is the one shared token clients must present (or set `[auth] tokens` to a token file, as in `docs/server.md`, to name each caller), and `GRAFTWOOD_UPSTREAM_TOKEN` is what this tier presents upstream. Give it a `service` token issued by the server so the server sees `service:<name>`.

## Operating notes

- A tier starts while the one above is down, serves what it has, and answers the rest "unavailable". Its health endpoint reports the tier itself, not its upstream.
- `/metrics` (Prometheus text) has `graftwood_hit_rate{tier=...}`, the number to watch (the target is above 0.99), with the counters behind it and store sizes, evictions and, for a daemon, warm start progress.
- Put a baked snapshot at `warm.snapshot` before a node starts to have it warm from its first minute.
- Clients find a daemon at `$XDG_RUNTIME_DIR/graftwood/daemon.sock` or `/run/graftwood/daemon.sock`, or by `daemon` / `GW_DAEMON`, and a cache by `cache_tier` / `GW_CACHE_TIER`; see `docs/cli.md`.

## Permissions

Give the cache and the daemon the same `auth.tokens` and `auth.policy` files as the server (see `docs/server.md`), and a `service` token each for talking upstream, with a policy rule that lets `kind:service` read. A tier then serves only callers who may read **all** of the repository they ask about, from what it holds; anyone with narrower access gets `Forbidden` from the tier and is served by the server instead (`gw` falls back by itself). Deploy the policy file to the server and every tier together: a tier enforces the copy it has. A tier with no policy serves any authenticated caller, so use that only where the token file is the whole access control (ADR 0049). `/metrics` reports `graftwood_denied_total`.
