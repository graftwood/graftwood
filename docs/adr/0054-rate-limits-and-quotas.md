# 0054: Rate limits and quotas

Status: Proposed. Roadmap: 8.3. Chosen by Claude while building Phase 8, awaiting confirmation.

## Context

Scion is meant to be rate limited, and graftwood serves CI fleets, people and agents from one server. Without limits, one job in a loop, a client retrying with no pause, or a leaked token can starve everyone else. Limits that live in each handler would differ between tiers and would run after the work was started.

## Decision

The transport enforces limits, per identity (ADR 0047), before any handler or store is touched, so every tier applies the same rules and a refused request costs almost nothing:

- **Requests per second:** a token bucket per identity, `quota.requests_per_sec` with `quota.request_burst` (default twice the rate, at least one). `Ping` is never counted, so health probing and keep-alives work for an identity that is over its limit.
- **Uploaded bytes per second:** a second bucket, `quota.upload_bytes_per_sec` with `quota.upload_burst_bytes`, charged by the size of `UploadBlob` frames. A blob bigger than the bucket is charged the whole bucket, so it is slow rather than impossible.
- **Open connections:** `quota.max_connections` per identity, checked at the handshake, so a flood of connections from one token cannot use up the server's connection limit.
- **Overrides:** `[[quota.override]]` names an identity as `kind:name` and replaces some numbers or sets `unlimited = true`. The identities the tiers use to talk upstream should be unlimited or generous, since one cache speaks for many clients.
- Every number defaults to zero, meaning no limit, so nothing changes until an operator sets one.

A refused request is answered with a new error code, `RateLimited` (20), whose message says how long to wait. It is retryable (clients treat it like `Unavailable`; `gw` exits 4 with "wait a moment, then try again"), and old clients, which treat an unknown code as `Internal`, still see a failure rather than a hang. New error codes are allowed within a protocol version (ADR 0052). Refusals are counted in `graftwood_rate_limited_total` and in `graftwood_wire_errors_total{code="rate_limited"}`.

## Consequences

- Fairness is per identity, so a shared token is one caller: give each job its own token to give it its own allowance. Anonymous callers share one allowance.
- Limits are per process. Several servers behind a load balancer each allow the configured rate, so the fleet-wide limit is the number of servers times it. A shared limiter would need a shared store on the request path and is not worth that cost.
- Limits are in memory and forgotten on restart. The table is bounded: identities idle for ten minutes are dropped once 4096 are held.
- There is no per-repository or per-path quota and no storage quota. Disk and blob growth are bounded by garbage collection (8.4) and by monitoring, not by refusing writes.
