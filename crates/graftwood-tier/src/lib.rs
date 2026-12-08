//! What the tiers that cache immutable objects share: the daemon (a disk store, a
//! watcher, a Unix socket) and the regional `graftwood-cache` (a memory store, a
//! network listener).
//!
//! Both answer `POST /v1/objects` the same way, so there is one implementation of it:
//!
//! - [`Objects`] says what a store already holds and what must be fetched, makes a
//!   request that wants a missing object *lead* its fetch while any others *follow* it,
//!   and checks every object against its id before it is stored or returned (one fetch
//!   per object, nothing unchecked kept or served);
//! - [`Bound`] limits the requests in flight to the upstream and queues a few more;
//! - [`serve_objects`] is the route's body: look up, fetch the rest from the upstream
//!   within the bound, verify, store, and answer in request order, or answer with the
//!   error that says what went wrong, and [`unavailable`] and [`answer`] are how.
//!
//! A tier is a cache of immutable data and holds nothing that cannot be refetched.

mod bound;
mod objects;
mod route;

pub use bound::Bound;
pub use objects::{Failure, Flight, Lead, Objects, Outcome, Plan, wait_for};
pub use route::{answer, failed, serve_objects, unavailable};
