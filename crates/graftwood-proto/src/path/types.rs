//! Definitions for repository paths.

use std::fmt;

use serde::de::{self, Deserializer};
use serde::{Deserialize, Serialize, Serializer};

const EMPTY: &str = "empty component";
const DOTS: &str = "`.` or `..` component";
const NUL: &str = "component contains NUL";
const SLASH: &str = "component contains `/`";
const COMPONENT_TOO_LONG: &str = "component longer than 255 bytes";
const PATH_TOO_LONG: &str = "path longer than 4096 bytes";

/// A relative, `/`-separated path inside a repository, checked on creation.
///
/// Paths compare as plain strings and travel as JSON strings; decoding a
/// string runs the same checks as [`RepoPath::new`].
///
/// ```
/// use graftwood_proto::RepoPath;
///
/// let path = RepoPath::new("docs/guide/intro.md")?;
/// assert_eq!(path.components().last(), Some("intro.md"));
/// assert_eq!(path.components().count(), 3);
/// assert!(RepoPath::new("docs/../secrets").is_err());
/// # Ok::<(), graftwood_proto::PathError>(())
/// ```
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct RepoPath(String);

impl RepoPath {
    /// Upper bound on the byte length of one component.
    pub const MAX_COMPONENT: usize = 255;
    /// Upper bound on the byte length of the full path text.
    pub const MAX_LEN: usize = 4096;

    /// Checks `text` and wraps it.
    ///
    /// The total length is judged first; after that the components are
    /// examined left to right and the first one that breaks a rule decides
    /// the error.
    ///
    /// # Errors
    ///
    /// Returns a [`PathError`] naming the rule when the path is longer than
    /// [`RepoPath::MAX_LEN`], or has an empty component, a `.` or `..`
    /// component, a component with a NUL, or a component longer than
    /// [`RepoPath::MAX_COMPONENT`].
    pub fn new(text: impl Into<String>) -> Result<Self, PathError> {
        let text = text.into();
        let rule = if text.len() > Self::MAX_LEN {
            Some(PATH_TOO_LONG)
        } else {
            text.split('/').find_map(component_violation)
        };
        match rule {
            Some(rule) => Err(PathError { path: text, rule }),
            None => Ok(Self(text)),
        }
    }

    /// The path as text.
    #[must_use]
    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The `/`-separated parts, first to last.
    pub fn components(&self) -> impl Iterator<Item = &str> {
        self.0.split('/')
    }
}

/// Names the rule a single path component breaks, or `None` if it is fine.
pub(crate) fn component_violation(component: &str) -> Option<&'static str> {
    if component.is_empty() {
        Some(EMPTY)
    } else if component == "." || component == ".." {
        Some(DOTS)
    } else if component.contains('\0') {
        Some(NUL)
    } else if component.contains('/') {
        Some(SLASH)
    } else if component.len() > RepoPath::MAX_COMPONENT {
        Some(COMPONENT_TOO_LONG)
    } else {
        None
    }
}

impl fmt::Display for RepoPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl Serialize for RepoPath {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.0)
    }
}

impl<'de> Deserialize<'de> for RepoPath {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::new(text).map_err(de::Error::custom)
    }
}

/// A rejected path: the text that was offered and the rule it broke.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct PathError {
    /// The text that was rejected.
    pub path: String,
    /// The rule that it broke, in words.
    pub rule: &'static str,
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid path {:?}: {}", self.path, self.rule)
    }
}

impl std::error::Error for PathError {}
