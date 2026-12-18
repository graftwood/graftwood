# 0053: Metrics and tracing

Status: Proposed. Roadmap: 8.2. Chosen by Claude while building Phase 8, awaiting confirmation.

## Context

Tier metrics (ADR 0045) say how well a cache is doing, but nothing said what any tier was being asked, how slowly it answered, or who was being refused. All three tiers serve requests through one transport, `graftwood-net`.

## Decision

The transport measures every request itself, so the server, cache and daemon report identical figures with no per-tier code:

- `graftwood_wire_requests_total{op}`, `graftwood_wire_request_errors_total{op}`, `graftwood_wire_errors_total{code}`, and a latency histogram `graftwood_wire_request_seconds{op}` with fixed buckets from 1 ms to 10 s.
- `graftwood_connections_active`, `_total`, `_rejected_total`, `graftwood_auth_failures_total` and `graftwood_slow_requests_total`.
- Every series carries a `tier` label, and operations are labelled by name, never by caller or repository, so cardinality is bounded (29 operations, 20 error codes).
- Recording is atomic counters only, so it is always on. The server exposes them at `/metrics` on its health listener, as the cache and daemon already do. The `wire_` prefix keeps them apart from the tier's own series.

Each request runs inside a tracing span `request{peer, who, op, id}`, entered on the blocking thread too, so anything a handler logs carries who asked for what. Completion is logged at `debug` (`request done`, `request refused`), at `error` for internal failures, and at `warn` when it took longer than `limits.slow_request_ms` (default 1000; long polls are exempt).

## Consequences

- Dashboards and alerts can be written once for all tiers.
- A request cannot be followed from the daemon through the cache to the server: the wire protocol carries a per-connection request number, not a trace ID. Adding one is a protocol change (ADR 0052) and is left until it is needed.
- Request bodies and object contents are never logged.
