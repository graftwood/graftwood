//! The cache and daemon tiers (tasks 6.1 to 6.9, ADRs 0042 to 0046).
//!
//! The three tiers, server, cache and daemon, answer the same object-reading
//! requests with the same bytes, over the same transport. A cache or a daemon
//! is therefore a server of immutable objects that remembers what it has been
//! asked for and asks the tier above only for what it lacks.

pub mod cache;
pub mod disk;
pub mod handler;
pub mod metrics;
pub mod process;
pub mod role;
pub mod store;
pub mod upstream;
pub mod warm;

pub use cache::CachingReader;
pub use handler::{ObjectReader, PassThrough, ReadHandler};
pub use role::{Role, TierError};
pub use upstream::{ClientUpstream, Upstream, UpstreamConfig};
