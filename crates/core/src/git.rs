//! Git object IDs, shared by import, export and the protocol (ADR 0068).

use std::error::Error;
use std::fmt;
use std::str::FromStr;

/// A git object ID: SHA-1 (20 bytes) or SHA-256 (32 bytes).
///
/// A repository uses one algorithm for its whole life, so the two never
/// appear mixed in one history. The enum keeps the length rather than padding
/// a SHA-1 out to 32 bytes, so a stored mapping cannot lose which algorithm
/// the repository used.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum GitOid {
    Sha1([u8; 20]),
    Sha256([u8; 32]),
}

impl GitOid {
    /// The length of a SHA-1 object ID.
    pub const SHA1_LEN: usize = 20;
    /// The length of a SHA-256 object ID.
    pub const SHA256_LEN: usize = 32;

    /// Wrap raw object-ID bytes, which must be 20 or 32 long.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, GitOidError> {
        match bytes.len() {
            Self::SHA1_LEN => {
                let mut oid = [0u8; Self::SHA1_LEN];
                oid.copy_from_slice(bytes);
                Ok(Self::Sha1(oid))
            }
            Self::SHA256_LEN => {
                let mut oid = [0u8; Self::SHA256_LEN];
                oid.copy_from_slice(bytes);
                Ok(Self::Sha256(oid))
            }
            found => Err(GitOidError::BadLength(found)),
        }
    }

    /// The raw object-ID bytes, 20 or 32 long.
    pub fn as_bytes(&self) -> &[u8] {
        match self {
            Self::Sha1(oid) => oid,
            Self::Sha256(oid) => oid,
        }
    }

    /// How many bytes the object ID is.
    pub fn len(&self) -> usize {
        self.as_bytes().len()
    }

    /// Git object IDs are never empty; this exists so `len` has its pair.
    pub fn is_empty(&self) -> bool {
        false
    }

    /// True for a SHA-1 repository.
    pub fn is_sha1(&self) -> bool {
        matches!(self, Self::Sha1(_))
    }

    /// True for a SHA-256 repository.
    pub fn is_sha256(&self) -> bool {
        matches!(self, Self::Sha256(_))
    }

    /// The canonical text form: lowercase hex, 40 or 64 characters.
    pub fn to_hex(&self) -> String {
        let bytes = self.as_bytes();
        let mut out = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            out.push(DIGITS[usize::from(byte >> 4)] as char);
            out.push(DIGITS[usize::from(byte & 0x0f)] as char);
        }
        out
    }

    /// Parse a hex object ID. Git prints lowercase; uppercase is accepted too,
    /// because git itself accepts it on input.
    pub fn from_hex(text: &str) -> Result<Self, GitOidError> {
        let raw = text.as_bytes();
        if raw.len() != Self::SHA1_LEN * 2 && raw.len() != Self::SHA256_LEN * 2 {
            return Err(GitOidError::BadLength(raw.len()));
        }
        let mut bytes = Vec::with_capacity(raw.len() / 2);
        for (index, pair) in raw.as_chunks::<2>().0.iter().enumerate() {
            bytes.push((nibble(pair[0], 2 * index)? << 4) | nibble(pair[1], 2 * index + 1)?);
        }
        Self::from_bytes(&bytes)
    }
}

const DIGITS: &[u8; 16] = b"0123456789abcdef";

fn nibble(c: u8, index: usize) -> Result<u8, GitOidError> {
    match c {
        b'0'..=b'9' => Ok(c - b'0'),
        b'a'..=b'f' => Ok(c - b'a' + 10),
        b'A'..=b'F' => Ok(c - b'A' + 10),
        _ => Err(GitOidError::BadHex(index)),
    }
}

impl fmt::Display for GitOid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl fmt::Debug for GitOid {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GitOid({})", self.to_hex())
    }
}

impl FromStr for GitOid {
    type Err = GitOidError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::from_hex(text)
    }
}

/// Why a text or byte form was not a git object ID.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitOidError {
    /// The value had neither the SHA-1 nor the SHA-256 length.
    BadLength(usize),
    /// A hex character was not a hex digit, at this character index.
    BadHex(usize),
}

impl fmt::Display for GitOidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BadLength(found) => write!(
                f,
                "a git object ID is 20 or 32 bytes (40 or 64 hex characters), found {found}"
            ),
            Self::BadHex(index) => {
                write!(
                    f,
                    "character {index} of the git object ID is not a hex digit"
                )
            }
        }
    }
}

impl Error for GitOidError {}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha1_hex_round_trips() {
        let oid = GitOid::from_bytes(&[0xab; GitOid::SHA1_LEN]).unwrap();
        assert!(oid.is_sha1());
        assert_eq!(oid.to_hex(), "ab".repeat(20));
        assert_eq!(GitOid::from_hex(&oid.to_hex()).unwrap(), oid);
        assert_eq!(oid.len(), 20);
    }

    #[test]
    fn sha256_hex_round_trips() {
        let oid = GitOid::from_bytes(&[0x01; GitOid::SHA256_LEN]).unwrap();
        assert!(oid.is_sha256());
        assert_eq!(oid.to_hex(), "01".repeat(32));
        assert_eq!(GitOid::from_hex(&oid.to_hex()).unwrap(), oid);
        assert_eq!("01".repeat(32).parse::<GitOid>().unwrap(), oid);
    }

    #[test]
    fn uppercase_and_mixed_case_are_accepted() {
        let text = "AB".repeat(20);
        assert_eq!(
            GitOid::from_hex(&text).unwrap(),
            GitOid::from_bytes(&[0xab; 20]).unwrap()
        );
    }

    #[test]
    fn bad_lengths_and_digits_are_rejected() {
        assert_eq!(
            GitOid::from_bytes(&[0; 19]),
            Err(GitOidError::BadLength(19))
        );
        assert_eq!(
            GitOid::from_hex(&"a".repeat(39)),
            Err(GitOidError::BadLength(39))
        );
        assert_eq!(
            GitOid::from_hex(&format!("z{}", "0".repeat(39))),
            Err(GitOidError::BadHex(0))
        );
    }
}
