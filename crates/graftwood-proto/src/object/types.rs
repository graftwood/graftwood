//! Definitions for object identity.

use std::fmt;
use std::str::FromStr;

use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize, Serializer};

/// The content hash that names an object: 32 bytes.
///
/// Its text form is 64 lowercase hexadecimal digits, two per byte, starting
/// with the first byte. On the wire an id is a JSON string holding that text.
///
/// ```
/// use graftwood_proto::ObjectId;
///
/// let id = ObjectId::from_bytes([0xab; 32]);
/// let text = id.to_string();
/// assert_eq!(text, "ab".repeat(32));
/// assert_eq!(text.parse::<ObjectId>(), Ok(id));
/// ```
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ObjectId([u8; ObjectId::LEN]);

impl ObjectId {
    /// The number of bytes in an id.
    pub const LEN: usize = 32;

    /// Wraps raw hash bytes.
    #[must_use]
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    /// Borrows the underlying 32 bytes.
    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

fn nibble(digit: char) -> Option<u8> {
    match digit {
        '0'..='9' => Some(digit as u8 - b'0'),
        'a'..='f' => Some(digit as u8 - b'a' + 10),
        _ => None,
    }
}

impl fmt::Display for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl fmt::Debug for ObjectId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ObjectId({self})")
    }
}

/// Why a string is not the text form of an [`ObjectId`].
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum ParseIdError {
    /// The string is not 64 bytes long; the payload is its length in bytes.
    Length(usize),
    /// The string holds a character that is not `0-9a-f`; the payload is the
    /// first such character.
    Digit(char),
}

impl fmt::Display for ParseIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Length(len) => write!(f, "object id must be 64 characters, got {len}"),
            Self::Digit(digit) => {
                write!(f, "object id holds {digit:?}, not a lowercase hex digit")
            }
        }
    }
}

impl std::error::Error for ParseIdError {}

impl FromStr for ObjectId {
    type Err = ParseIdError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        if text.len() != 2 * Self::LEN {
            return Err(ParseIdError::Length(text.len()));
        }
        let mut values = Vec::with_capacity(text.len());
        for digit in text.chars() {
            values.push(nibble(digit).ok_or(ParseIdError::Digit(digit))?);
        }
        let mut bytes = [0_u8; Self::LEN];
        for (i, byte) in bytes.iter_mut().enumerate() {
            *byte = (values[2 * i] << 4) | values[2 * i + 1];
        }
        Ok(Self(bytes))
    }
}

impl Serialize for ObjectId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ObjectId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        text.parse().map_err(de::Error::custom)
    }
}

/// The kinds of object a repository stores.
///
/// On the wire a kind is its snake-case name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ObjectKind {
    /// File contents.
    Blob,
    /// A directory listing.
    Tree,
    /// A recorded set of changes.
    Changeset,
}

impl ObjectKind {
    /// The kind's name, which is also the word that opens the header of the
    /// bytes that get hashed, and so is part of how ids are derived.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Blob => "blob",
            Self::Tree => "tree",
            Self::Changeset => "changeset",
        }
    }
}
