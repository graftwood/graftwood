//! Object transfer: naming objects to fetch and listing objects that were stored.

mod types;

pub use types::{FetchObjects, StoredObjects};

#[cfg(test)]
mod test;
