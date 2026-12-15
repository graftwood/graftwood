# 0020: The wire protocol

Status: Proposed. Roadmap: 3.18. Chosen by Claude while building Phase 3, awaiting confirmation.

## Decision
The protocol that ADR 0002 called for is specified in `docs/wire.md` and implemented in `graftwood-proto`.

- **Length-prefixed frames on a byte stream.** A 4-byte big-endian length then a payload. The limit is checked before the payload is read, and the payload is read as it arrives, so a claimed length reserves nothing.
- **A hello in each direction first**, with a marker, a version list, a client name and opaque credentials. The server picks the highest common version. This is where authentication plugs in (task 7.1) and where versions are negotiated.
- **Strict request and reply, in order, with ids.** Every request has a number the reply echoes. A connection is handled one request at a time, so there is no multiplexing and no head-of-line surprises to reason about. Concurrency comes from many connections.
- **The same primitives as the object encoding** (ADR 0005): varints, length-prefixed strings and bytes, raw 32-byte IDs. Objects that already have a canonical encoding (changesets, trees) are carried in it, and blobs travel as their storage frames (ADR 0011), which the receiver verifies against the ID.
- **Strict decoding.** Counts and lengths are bounded by the bytes present, trailing bytes and unknown tags are errors, and a decoded message re-encodes to the same bytes. A property test checks that last point against corrupted messages.
- **Expected outcomes are answers, not errors.** A lost race, a conflict, a missing object are returned as data. Errors are for requests that could not be carried out, and carry a stable code, a message and, where it applies, the ID concerned.
- **Long waits are long polls**, not server pushes. `RefUpdates` takes a wait time, so subscribing needs no extra machinery on either side.

## Why
A hand-specified binary protocol keeps the wire format stable, small and cheap to verify, and consistent with how objects are already encoded, at the cost of writing the codec ourselves (ADR 0002). Strict, in-order request and reply is the simplest model that supports everything needed now and makes failures easy to reason about. It can be extended with versioned additions if profiling shows a need for pipelining or streaming.

## Consequences
- Large blobs travel in one frame, up to the 257 MiB limit. Chunked and resumable transfer (task 5.3) will need new operations, which means a new protocol version.
- A client that wants parallelism opens several connections.
- Everything the server can do is reachable through these 25 operations, and nothing else. Adding an operation is a protocol change.

## Open
Pipelining many requests on one connection with out-of-order replies, and streaming large blobs in chunks, are possible later versions.
