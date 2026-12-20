# Example deployments

For which of these to run and how to size it, read [`docs/deployment.md`](../docs/deployment.md) first.

Starting points, not a product: copy what you need and change what is marked `CHANGE`. Every configuration here is checked by the real binaries (`crates/server/tests/deploy.rs`), so they stay valid as the software changes. The container images and operating-system packages are built by the release workflow; the names below (`ghcr.io/graftwood/graftwood-server:0.1.0`) are what the first release is called.

```
   jobs, people, agents          (write and query: straight to the server)
        │            │
   ┌────▼────┐       │
   │ daemon  │ one per node, shared by every job on it     deploy/*/daemon*
   └────┬────┘       │
   ┌────▼────┐       │
   │  cache  │ a few per region, memory only               deploy/*/cache*
   └────┬────┘       │
   ┌────▼────────────▼──┐
   │       server       │ one, on a persistent disk         deploy/*/server*
   └────────────────────┘
```

A daemon talks only to a cache and a cache only to the server (ADR 0042). Reads of trees and blobs go down this chain and fall back outward when a tier is down; writes and queries go to the server.

| Directory | What it is |
|---|---|
| `config/` | The three configuration files for a production host, with TLS, a token file and a permission policy. |
| `systemd/` | Hardened units for the three binaries, and timers for the hourly backup and the weekly garbage collection and integrity check. |
| `kubernetes/` | A StatefulSet for the server, a Deployment for caches, a DaemonSet for daemons, CronJobs for backup and maintenance, and NetworkPolicies that enforce the tiering. |
| `docker/` | A compose file and plain-TCP configurations for trying it on one machine. Not for anyone else's use: one shared token, no TLS. |

## Before you go live

1. **TLS on every network listener**, with a certificate whose name clients use, and the CA given to the tiers (`upstream.ca`). The software refuses plain TCP on a non-loopback address unless told `allow_insecure`.
2. **A token per caller**, not one shared token: `graftwood-server token new NAME --kind job|person|agent|service`. Give each cache and daemon a `service` token and an unlimited `[[quota.override]]` for it. Each job its own token means each job its own rate limit.
3. **A permission policy** (`docs/server.md`), copied unchanged to the server and every tier. A tier enforces the copy it has.
4. **Backups, off the machine, and a restore you have rehearsed** (`docs/operations.md`). The timers and CronJobs here make the backup; copying it elsewhere is yours.
5. **Probes and drain**: point liveness at `/livez` and readiness at `/readyz` on the health port, and keep `shutdown_delay_secs` plus `shutdown_grace_secs` below the orchestrator's stop timeout (the units and manifests here do, and a test checks it).
6. **Keep the health port off the public network.** It serves `/metrics`; scrape it, alert on `graftwood_hit_rate`, request latency and errors, and the age of the newest backup.

## Things to know

- **One server.** The metadata store is SQLite, so there is one writer; the design scales reads with more caches and daemons, not more servers. `docs/benchmarks.md` shows what one server sustains.
- **The daemon's socket is owner-only.** Jobs on a node must run as the daemon's user (the Kubernetes example uses uid 10001 for both), or the daemon should listen on loopback TCP with a token.
- **S3 blob storage** works for serving; `gc` cannot yet sweep blobs there, and `backup` needs `--metadata-only` with the bucket backed up by your provider (`docs/operations.md`).
- **Sizing.** A cache's `memory_mb` should hold the revisions people have checked out recently; a daemon's `disk_mb` should hold a few. Watch `graftwood_hit_rate` (target above 0.99 for a daemon; a cache can do at most (N−1)/N for new objects with N nodes behind it).
