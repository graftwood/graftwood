//! `graftwood-cache`: a regional, read-through cache of immutable objects.
//!
//! The cache sits between daemons and the server. It answers `POST /v1/objects`, the one
//! object read, from memory, fetches what it lacks from its upstream (always the server) in
//! one request, checks every object against its id before it keeps or returns it, and
//! shares one fetch among concurrent requests for the same object. Every other route is a
//! `404`: the cache holds no refs, no log, and no derived data, and is never sent a
//! credential that can write.
//!
//! It is disposable. Everything in it is immutable and was verified on the way in, so a
//! restart empties it and costs refetching, never correctness.
//!
//! What the cache deliberately does *not* hold: mutable data, writes, and a disk store. The
//! logic of fetching once, verifying, and bounding is the daemon's, shared through
//! `graftwood-tier`, so the two tiers cannot disagree about it.

#![cfg(unix)]

mod config;
mod error;
mod http;
mod store;

pub use config::{CacheConfig, DEFAULT_LISTEN};
pub use error::{Error, Result};
pub use http::{Cache, shutdown_signal};
pub use store::Generations;
