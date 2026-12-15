//! Repository identifiers (ADR 0004).
//!
//! One service hosts many repositories, so every key, RPC and storage row
//! carries a [`RepoId`] from the start. It is a short, lowercase, URL- and
//! path-safe name.
//!
//! Rules: 1 to 64 bytes, the first an ASCII lowercase letter or digit, the rest
//! lowercase letters, digits, `.`, `_` or `-`. Lowercase only keeps names
//! unambiguous on case-insensitive volumes, and starting with a letter or digit
//! rules out `.`, `..` and leading dashes that command lines would misread.

use std::error::Error;
use std::fmt;
use std::str::FromStr;

/// Longest allowed repository name, in bytes.
pub const MAX_REPO_ID_LEN: usize = 64;

/// Why a repository name was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RepoIdError {
    Empty,
    TooLong {
        len: usize,
    },
    /// The first byte was not a lowercase letter or digit.
    BadStart,
    /// A later byte was not allowed.
    BadChar {
        index: usize,
    },
}

impl fmt::Display for RepoIdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("repository name is empty"),
            Self::TooLong { len } => {
                write!(
                    f,
                    "repository name is {len} bytes, the limit is {MAX_REPO_ID_LEN}"
                )
            }
            Self::BadStart => f.write_str("repository name must start with a-z or 0-9"),
            Self::BadChar { index } => {
                write!(
                    f,
                    "byte {index} of the repository name is not a-z, 0-9, `.`, `_` or `-`"
                )
            }
        }
    }
}

impl Error for RepoIdError {}

/// The name of a repository within one graftwood service.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepoId(String);

impl RepoId {
    pub fn new(name: &str) -> Result<Self, RepoIdError> {
        let bytes = name.as_bytes();
        let Some(&first) = bytes.first() else {
            return Err(RepoIdError::Empty);
        };
        if bytes.len() > MAX_REPO_ID_LEN {
            return Err(RepoIdError::TooLong { len: bytes.len() });
        }
        if !(first.is_ascii_lowercase() || first.is_ascii_digit()) {
            return Err(RepoIdError::BadStart);
        }
        for (index, &b) in bytes.iter().enumerate().skip(1) {
            let ok =
                b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'.' | b'_' | b'-');
            if !ok {
                return Err(RepoIdError::BadChar { index });
            }
        }
        Ok(Self(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RepoId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for RepoId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RepoId({:?})", self.0)
    }
}

impl AsRef<str> for RepoId {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for RepoId {
    type Err = RepoIdError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::new(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_reasonable_names() {
        for ok in [
            "a",
            "0",
            "monorepo",
            "my-repo",
            "my_repo",
            "repo.v2",
            "9lives",
            "a-b_c.d-1",
            &"x".repeat(MAX_REPO_ID_LEN),
        ] {
            assert_eq!(RepoId::new(ok).unwrap().as_str(), ok);
        }
    }

    #[test]
    fn rejects_bad_names() {
        assert_eq!(RepoId::new(""), Err(RepoIdError::Empty));
        assert_eq!(
            RepoId::new(&"x".repeat(MAX_REPO_ID_LEN + 1)),
            Err(RepoIdError::TooLong {
                len: MAX_REPO_ID_LEN + 1
            })
        );
        for bad_start in [".", "..", ".hidden", "-flag", "_x", "A", "/", "é"] {
            assert_eq!(
                RepoId::new(bad_start),
                Err(RepoIdError::BadStart),
                "{bad_start:?}"
            );
        }
        assert_eq!(RepoId::new("aB"), Err(RepoIdError::BadChar { index: 1 }));
        assert_eq!(RepoId::new("a/b"), Err(RepoIdError::BadChar { index: 1 }));
        assert_eq!(RepoId::new("a b"), Err(RepoIdError::BadChar { index: 1 }));
        assert_eq!(RepoId::new("ab\0"), Err(RepoIdError::BadChar { index: 2 }));
        assert_eq!(RepoId::new("ab\n"), Err(RepoIdError::BadChar { index: 2 }));
        assert_eq!(RepoId::new("aé"), Err(RepoIdError::BadChar { index: 1 }));
    }

    #[test]
    fn parses_and_displays() {
        let id: RepoId = "my-repo".parse().unwrap();
        assert_eq!(id.to_string(), "my-repo");
        assert_eq!(format!("{id:?}"), "RepoId(\"my-repo\")");
        assert!("Bad".parse::<RepoId>().is_err());
    }

    #[test]
    fn ordering_is_bytewise() {
        let mut ids: Vec<RepoId> = ["b", "a.b", "a", "a-b"]
            .iter()
            .map(|s| s.parse().unwrap())
            .collect();
        ids.sort();
        let sorted: Vec<&str> = ids.iter().map(RepoId::as_str).collect();
        assert_eq!(sorted, ["a", "a-b", "a.b", "b"]);
    }
}
