//! Content-addressed object identifiers.
//!
//! Every ID is a 32-byte BLAKE3 hash (ADR 0001). Blob, tree and changeset
//! hashes are domain-separated with distinct key-derivation contexts, so the
//! same bytes hashed as different kinds of object never produce the same ID.
//! The text form is 64 lowercase hex characters (ADR 0009).
//!
//! The context strings are part of the on-disk format. Changing one changes
//! every ID of that kind, so bump the trailing version and write an ADR.

use std::error::Error;
use std::fmt;
use std::str::FromStr;

/// Length in bytes of every object ID.
pub const ID_LEN: usize = 32;

const HEX_LEN: usize = ID_LEN * 2;

const BLOB_CONTEXT: &str = "graftwood 2026-12-15 blob id v1";
const TREE_CONTEXT: &str = "graftwood 2026-12-15 tree id v1";
const CHANGESET_CONTEXT: &str = "graftwood 2026-12-15 changeset id v1";

fn hash_in_context(context: &str, data: &[u8]) -> [u8; ID_LEN] {
    blake3::Hasher::new_derive_key(context)
        .update(data)
        .finalize()
        .into()
}

/// Why a text ID could not be parsed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IdParseError {
    /// The text was not exactly 64 bytes long.
    BadLength { found: usize },
    /// A byte was not a lowercase hex digit.
    BadChar { index: usize },
}

impl fmt::Display for IdParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadLength { found } => {
                write!(f, "expected {HEX_LEN} hex characters, found {found} bytes")
            }
            Self::BadChar { index } => {
                write!(f, "byte {index} is not a lowercase hex digit")
            }
        }
    }
}

impl Error for IdParseError {}

fn encode_hex(bytes: &[u8; ID_LEN]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(HEX_LEN);
    for byte in bytes {
        out.push(DIGITS[usize::from(byte >> 4)] as char);
        out.push(DIGITS[usize::from(byte & 0x0f)] as char);
    }
    out
}

fn nibble(c: u8, index: usize) -> Result<u8, IdParseError> {
    match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        _ => Err(IdParseError::BadChar { index }),
    }
}

fn decode_hex(text: &str) -> Result<[u8; ID_LEN], IdParseError> {
    let raw = text.as_bytes();
    if raw.len() != HEX_LEN {
        return Err(IdParseError::BadLength { found: raw.len() });
    }
    let mut out = [0u8; ID_LEN];
    for (i, pair) in raw.as_chunks::<2>().0.iter().enumerate() {
        out[i] = (nibble(pair[0], 2 * i)? << 4) | nibble(pair[1], 2 * i + 1)?;
    }
    Ok(out)
}

macro_rules! define_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
        pub struct $name([u8; ID_LEN]);

        impl $name {
            /// Wrap raw hash bytes, for example ones read from storage.
            pub const fn from_bytes(bytes: [u8; ID_LEN]) -> Self {
                Self(bytes)
            }

            /// The raw hash bytes.
            pub const fn as_bytes(&self) -> &[u8; ID_LEN] {
                &self.0
            }

            /// The canonical text form: 64 lowercase hex characters.
            pub fn to_hex(&self) -> String {
                encode_hex(&self.0)
            }

            /// Parse the canonical text form. Uppercase is rejected.
            pub fn from_hex(text: &str) -> Result<Self, IdParseError> {
                decode_hex(text).map(Self)
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.to_hex())
            }
        }

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "({})"), self.to_hex())
            }
        }

        impl FromStr for $name {
            type Err = IdParseError;

            fn from_str(text: &str) -> Result<Self, Self::Err> {
                Self::from_hex(text)
            }
        }
    };
}

define_id! {
    /// Hash of a blob's raw, uncompressed content.
    BlobId
}

define_id! {
    /// Hash of a tree's canonical encoding.
    TreeId
}

define_id! {
    /// Hash of a changeset's canonical encoding.
    ChangesetId
}

impl BlobId {
    /// The ID of a blob with this content.
    pub fn of(content: &[u8]) -> Self {
        Self(hash_in_context(BLOB_CONTEXT, content))
    }
}

impl TreeId {
    /// The ID of a tree whose canonical encoding is `encoded`.
    pub fn of_encoded(encoded: &[u8]) -> Self {
        Self(hash_in_context(TREE_CONTEXT, encoded))
    }
}

impl ChangesetId {
    /// The ID of a changeset whose canonical encoding is `encoded`.
    pub fn of_encoded(encoded: &[u8]) -> Self {
        Self(hash_in_context(CHANGESET_CONTEXT, encoded))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trips() {
        let id = BlobId::of(b"hello");
        let text = id.to_hex();
        assert_eq!(text.len(), 64);
        assert_eq!(BlobId::from_hex(&text), Ok(id));
        assert_eq!(text.parse::<BlobId>(), Ok(id));
        assert_eq!(id.to_string(), text);
    }

    #[test]
    fn all_byte_values_survive_hex() {
        let mut bytes = [0u8; ID_LEN];
        for (i, b) in bytes.iter_mut().enumerate() {
            *b = (i as u8).wrapping_mul(8).wrapping_add(7);
        }
        let id = TreeId::from_bytes(bytes);
        assert_eq!(TreeId::from_hex(&id.to_hex()).unwrap().as_bytes(), &bytes);
    }

    #[test]
    fn rejects_bad_text() {
        let good = BlobId::of(b"x").to_hex();
        assert_eq!(
            BlobId::from_hex(&good[..63]),
            Err(IdParseError::BadLength { found: 63 })
        );
        assert_eq!(
            BlobId::from_hex(&format!("{good}0")),
            Err(IdParseError::BadLength { found: 65 })
        );
        assert_eq!(
            BlobId::from_hex(&good.to_uppercase()),
            // Digits survive uppercasing, so find the first letter.
            Err(IdParseError::BadChar {
                index: good.find(|c: char| c.is_ascii_lowercase()).unwrap()
            })
        );
        let mut bad = good.clone();
        bad.replace_range(5..6, "g");
        assert_eq!(
            BlobId::from_hex(&bad),
            Err(IdParseError::BadChar { index: 5 })
        );
        assert!(BlobId::from_hex("").is_err());
    }

    #[test]
    fn matches_blake3_key_derivation() {
        let content = b"some content";
        assert_eq!(
            BlobId::of(content).as_bytes(),
            &blake3::derive_key(BLOB_CONTEXT, content)
        );
        assert_eq!(
            TreeId::of_encoded(content).as_bytes(),
            &blake3::derive_key(TREE_CONTEXT, content)
        );
        assert_eq!(
            ChangesetId::of_encoded(content).as_bytes(),
            &blake3::derive_key(CHANGESET_CONTEXT, content)
        );
    }

    #[test]
    fn kinds_are_domain_separated() {
        let bytes = b"identical input";
        let blob = *BlobId::of(bytes).as_bytes();
        let tree = *TreeId::of_encoded(bytes).as_bytes();
        let changeset = *ChangesetId::of_encoded(bytes).as_bytes();
        assert_ne!(blob, tree);
        assert_ne!(blob, changeset);
        assert_ne!(tree, changeset);
        // And none of them is the plain, un-separated hash.
        assert_ne!(&blob, blake3::hash(bytes).as_bytes());
    }

    #[test]
    fn equal_content_gives_equal_ids() {
        assert_eq!(BlobId::of(b"same"), BlobId::of(b"same"));
        assert_ne!(BlobId::of(b"same"), BlobId::of(b"different"));
    }

    #[test]
    fn debug_names_the_type() {
        let id = ChangesetId::from_bytes([0xab; ID_LEN]);
        assert_eq!(
            format!("{id:?}"),
            format!("ChangesetId({})", "ab".repeat(32))
        );
    }
}
