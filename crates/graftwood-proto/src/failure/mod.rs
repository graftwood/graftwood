//! Failure reporting: the body a server sends when a call does not succeed.

mod types;

pub use types::ErrorBody;

#[cfg(test)]
mod test;
