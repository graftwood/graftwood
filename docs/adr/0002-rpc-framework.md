# 0002: RPC framework

Status: Accepted. Roadmap: 0.5 (RPC part).

## Decision
Build custom framing over tokio instead of using gRPC. All three tiers (daemon, cache, server) and the client speak the same protocol, expressed by the `ObjectService` trait in `graftwood-proto`.

## Why
Full control over resumable streaming and zero-copy blob transfer, which the fetch model depends on. Object fetches are immutable by hash, so caches can answer them without coordination.

## Consequences
- We own the wire format, framing, versioning and tooling. Protocol versioning (task 7.8) must be designed in from the start, so the first frame carries a version.
- No generated clients. Any non-Rust client must implement the framing by hand.
- The first task under this ADR is a short wire-format spec in `docs/`, written before the transport.

## Open
Serialization format for messages and for hashed objects is still undecided (roadmap 0.5, second half). Hashed objects need a canonical encoding that never depends on a library's output staying stable.
