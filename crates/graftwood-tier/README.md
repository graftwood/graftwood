# graftwood-tier

What the tiers that cache immutable objects share: the daemon (a disk store, a file watcher, a Unix
socket) and `graftwood-cache` (a memory store, a network listener). Both answer `POST /v1/objects`, and
this crate is the one implementation of that route's logic
([`docs/specs/graftwood-network-tiers.md`](../../docs/specs/graftwood-network-tiers.md)).

## What it holds

- **`Objects`**: what a store holds and what must be fetched. A request for a missing object *leads* its
  fetch and any other request for it *follows*, so each object is fetched from the upstream once however
  many callers ask; every object is checked against its id before it is stored or returned.
- **`Bound`**: how many requests may be in flight to the upstream, and how many may wait; one more is
  refused (`Unavailable`, with `processed: false`, so a caller knows nothing was forwarded).
- **`serve_objects`**: the route's body, and the helpers `answer`, `failed`, and `unavailable` that shape
  its responses.

## What it does not hold

- **A store.** Each tier brings its own (`graftwood-daemon`'s disk store, `graftwood-cache`'s memory one).
- **A listener or a route table.** Each tier mounts the route itself, so the cache can refuse everything else.
- **Anything mutable.** A tier is a cache of immutable data and holds nothing that cannot be refetched.

## Constraints

- **Nothing unchecked is kept or served.** A forged object from the upstream is neither stored nor
  returned, and the waiting followers get the failure.
- **No follower waits forever.** If the request leading an object's fetch goes away before it answers, its
  followers are told so (`Abandoned`, answered `Unavailable`, which a client retries) instead of waiting; a
  failure the leader hits is delivered to every follower of that object.
