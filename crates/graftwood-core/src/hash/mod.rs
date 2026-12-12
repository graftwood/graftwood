//! How an object's id is computed from its kind and payload.

use graftwood_proto::{ObjectId, ObjectKind};

/// Computes the id an object has in a repository.
///
/// The id is the 32-byte BLAKE3 digest of a short header followed by the
/// payload. The header is the kind's name, a space, the payload length in
/// decimal digits, and a NUL byte. Since the kind and the length are hashed
/// along with the bytes, equal payloads of different kinds get different ids.
///
/// ```
/// use graftwood_core::{ObjectKind, object_id};
///
/// let bytes = b"fn main() {}\n";
/// let as_blob = object_id(ObjectKind::Blob, bytes);
/// // The same bytes hash to the same id every time...
/// assert_eq!(as_blob, object_id(ObjectKind::Blob, bytes));
/// // ...but filing them under another kind changes it.
/// assert!(as_blob != object_id(ObjectKind::Changeset, bytes));
/// ```
#[must_use]
pub fn object_id(kind: ObjectKind, payload: &[u8]) -> ObjectId {
    let header = format!("{} {}\0", kind.name(), payload.len());
    let mut hasher = blake3::Hasher::new();
    hasher.update(header.as_bytes()).update(payload);
    ObjectId::from_bytes(*hasher.finalize().as_bytes())
}

#[cfg(test)]
mod test;
