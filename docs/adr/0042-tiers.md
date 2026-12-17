# 0042: The three tiers

Status: Proposed. Roadmap: 6.1. Chosen by Claude while building Phase 6, awaiting confirmation.

## Decision
- **One transport for all three.** The transport (framing, handshake, limits, TLS, authentication hook, graceful shutdown, health endpoint) is its own crate, `graftwood-net`, and anything that answers requests implements its `Handler` trait. The server, cache and daemon are therefore served by the same code, so they speak the same protocol with the same limits and behave the same when stopped.
- **Identical object reads.** The cache and the daemon answer operations 0 to 4 (ping, changeset, root tree, tree, blob) with the same bytes the server does. A test sends one request script to all three and compares the encoded replies, including answers for objects that do not exist.
- **Only object reads.** A tier answers every other operation with `BadRequest` and says to send it to the server. A tier that forwarded writes would act for a client with the tier's own credentials, which is an identity problem waiting for permissions (Phase 7), and it would put writes on a path with caches in it. Clients send writes and queries to the server directly (task 6.9).
- **Strict tiering.** A daemon talks only to a cache, and a cache only to a server. Each tier announces itself in the handshake (`graftwood-cache 0.1.0`), and every upstream connection is checked, each time it is made, to reach the tier above. A daemon pointed at a server, a cache at a cache, or anything at something unknown is refused with an error that explains why. This is what keeps failure domains apart: a cache outage can only ever show up as unavailable misses at the daemons below it, never as load on the server.
- **Upstream failures are `Unavailable`, not `Internal`.** A transient failure above is reported to the client as "try again shortly", so clients and the tiers below can tell an outage from a bug.
- **Everything cached is verified.** Whatever a tier receives from above is checked against the ID asked for before it is used or kept. The one exception is the root tree of a changeset, a fact the server computed that nothing in the answer can verify.

## Consequences
- A tier must be started pointing at the right neighbour. That is a configuration error found at startup, not a mystery found in production.
