//! Object identity: the content hash that names every stored object, and the kinds of object there are.

mod types;

pub use types::{ObjectId, ObjectKind, ParseIdError};

#[cfg(test)]
mod test;
