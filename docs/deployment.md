# Choosing a deployment

graftwood has three tiers: the **server**, a regional **cache** and a per-node **daemon**. You do not need all three. This page says which to run for a team and which for a large fleet, and what to add as you grow. The files to copy are in [`deploy/`](../deploy/README.md); the packages and the container image are described in [`install.md`](install.md) and [`container.md`](container.md).

## How the tiers fit

```
 clients (people, agents, CI jobs)
   │  writes and queries: always straight to the server
   │  reads of trees and blobs: daemon, then cache, then server
   ▼
 daemon   one per node, on the node, serves the jobs on it       (unix socket)
   ▼
 cache    a few per region, memory only, serves many daemons     (network, TLS)
   ▼
 server   one, on a persistent disk, the only tier that writes   (network, TLS)
```

- A tier asks only the tier directly above it. **A daemon's upstream must be a cache**; it will not talk to a server. A cache's upstream must be a server. Every connection checks this (ADR 0042).
- The daemon is local to the machine that runs the jobs. The cache is not: it is a shared service for a whole region, usually on its own hosts.
- Without a daemon or a cache, a client reads from the server directly. Nothing else changes, so you can add tiers later without touching repositories or clients.
- There is **one server**. The metadata store is SQLite, so there is one writer. Reads scale by adding caches and daemons; writes do not scale out. `benchmarks.md` shows what one server sustains.

## Which setup

| | Small | Enterprise |
|---|---|---|
| Who | One team or a few, up to some dozens of people, agents and CI jobs, in one site or one cloud region | Hundreds of CI nodes checking out the same revisions all day, in one or more regions |
| Server | One, on a VM or a container with a local persistent disk | One, on a dedicated host or a StatefulSet with a local persistent disk |
| Cache | None | Two or more per region, behind one address |
| Daemon | None | One per CI node (and optionally per developer host) |
| Tokens | One per person and per job | One per person and per job, plus a `service` token for each cache and daemon |
| Permissions | A policy if directories differ in sensitivity | A policy, copied unchanged to the server and every tier |
| Backups | Timer on the server, copied off the machine | The same, with a restore you have rehearsed |
| Observability | Health endpoint and a log | `/metrics` from every tier, with alerts |

## Small deployment

**Run:** one `graftwood-server` and nothing else.

1. **Install** the `graftwood-server` package on a Linux VM (it installs the backup and maintenance timers), or run the container image with a volume at `/var/lib/graftwood`. People and CI jobs install `graftwood-client`.
2. **Keep the data on the VM's own disk.** The default configuration uses SQLite and a blob directory under one data directory. Size the disk for your history and for a backup copy beside it.
3. **Protect the network listener.** Use TLS (`deploy/config/server.toml` has it) or keep the server on a private network and reach it through a VPN or a TLS-terminating proxy. The server refuses plain TCP on a non-loopback address unless told `allow_insecure`; do not do that on a shared network.
4. **Issue a token to each caller**, so that revoking one person or one job does not affect anyone else:

   ```sh
   graftwood-server --config server.toml token new alice --kind person
   graftwood-server --config server.toml token new ci-nightly --kind job --days 30
   ```

5. **Back up off the machine.** The timer makes an hourly backup; copying it elsewhere is yours to arrange. Do a restore on a spare machine once (`operations.md`).
6. **Leave the weekly garbage collection and integrity check timers on.**

**You can skip** the cache, the daemon and the Kubernetes manifests. Checkouts go to the server directly. `benchmarks.md` shows what one server sustains, so compare it with your own load.

**Add a cache and daemons when** many jobs start at the same time and fetch the same revisions, so that the server's network or CPU is busy serving the same bytes again and again. A sign of this is a server whose request rate follows your CI schedule. That is the point to move to the enterprise layout below. For a small number of CI nodes, one cache host and a daemon on each node is enough.

## Enterprise deployment

**Run:** one server, two or more caches per region, a daemon on every node.

**Server**
- One instance with a local persistent disk, from the StatefulSet in `deploy/kubernetes/server.yaml` or the systemd unit. Put it where a loss of the machine is recoverable: backups are the way back, because there is no second server to fail over to.
- Keep the blobs on the local disk. S3 blob storage works for serving, but `gc` cannot yet sweep blobs there and backups need `--metadata-only`, with the bucket protected by your provider (`operations.md`).
- Keep the health port off the public network. Scrape `/metrics` from it.

**Caches**
- Run at least two per region, behind one address (a Kubernetes Service, a load balancer or DNS), so one restart does not leave the region without a cache. They hold objects in memory only and need no backup.
- Size `memory_mb` to the working set of recently checked-out revisions. A cache can do at most (N−1)/N for new objects with N nodes behind it, so its hit rate improves as the fleet grows; the target is above 99% at 100 or more nodes.
- Give each cache a `service` token issued by the server, with an unlimited `[[quota.override]]`, so the server sees `service:<name>` and does not rate-limit it as a job.
- A cache that is down or cold must not load the server. This is tested (`crates/tier/tests/isolation.rs`), so a cache outage is a slowdown, not an outage of the server.

**Daemons**
- One per node, from the DaemonSet or the `graftwood-daemon` package, pointing at the region's cache address. If the cache is down, a daemon serves what it has, and clients fall back to the server for the rest.
- Size `disk_mb` for a few revisions. Turn on the warm start and, if you build node images, bake a snapshot into them so nodes warm from their first minute.
- The daemon's socket belongs to its owner. Jobs on the node must run as the daemon's user, or the daemon should listen on loopback TCP with a token.

**Across regions**
- Run a cache tier in each region, each pointing at the one server. A miss in a distant region costs a round trip to the server, so size those caches generously. This is how the design intends it to work. The tests run a server, cache and daemon in one process, so check the latency from your own regions.

**For everyone**
- **TLS on every network listener**, with the CA given to the tiers (`upstream.ca`). Enforce the tiering in the network too: the NetworkPolicies in `deploy/kubernetes/networkpolicy.yaml` allow daemons to reach only caches and caches to reach only the server.
- **A token per caller.** One token per job means one rate limit per job, and revocation without disruption.
- **A permission policy**, copied unchanged to the server and every tier. A tier enforces the copy it has, so a stale copy is a hole (`server.md`).
- **Drain and probes.** Point liveness at `/livez` and readiness at `/readyz`, and keep `shutdown_delay_secs` plus `shutdown_grace_secs` below the stop timeout. The example units and manifests do, and a test checks it.
- **Alert on** `graftwood_hit_rate` per tier, request latency and error counts, and the age of the newest backup.
- **Plan upgrades.** Protocol versions are negotiated and kept (`compatibility.md`). Upgrade the server first (take a backup: there is no downgrade), then caches and daemons, then clients (`compatibility.md`).

## Growing from small to enterprise

Nothing is migrated. Repositories, tokens and the policy stay where they are on the server.

1. Add one cache host in front of the server, with a `service` token, and point a few CI nodes at it with `GW_CACHE_TIER`. Watch `graftwood_hit_rate` and the server's request rate.
2. Install a daemon on the CI nodes and point each at the cache. Clients find it at the default socket.
3. Add a second cache behind the same address, then move to the manifests in `deploy/kubernetes` if you run on Kubernetes.
4. Add caches in other regions as nodes appear there.

## Limits to plan around

- **One server, no failover.** Recovery is a restore from backup, so the age of the newest backup is the most you lose. Make the backup interval and the restore time something you can live with. Landing throughput is that of one writer.
- **Writes and queries are never cached.** Landing, refs, history, blame and search go to the server. Caches and daemons only take over the reads of immutable trees and blobs.
