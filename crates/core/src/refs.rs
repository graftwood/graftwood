//! Refs are intentionally rare (main and release branches). Moving one is a
//! compare-and-swap, separate from changeset creation.
//!
//! A ref name follows the same rules as a repository path (ADR 0007): one or
//! more `/`-separated components, none empty, `.` or `..`, no NUL, at most 255
//! bytes per component and 4096 in all. That allows names such as `main` and
//! `release/1.2` and keeps them safe to use in file names and URLs.

use std::fmt;
use std::str::FromStr;

use crate::changeset::ChangesetId;
use crate::path::{PathError, RepoPath};

#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RefName(String);

/// One entry in a repository's ref-update log.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefUpdate {
    /// Position in the log, starting at 1 and increasing by 1 per update.
    pub seq: u64,
    pub name: RefName,
    /// The value before the update, or `None` if the ref was created.
    pub old: Option<ChangesetId>,
    /// The value after the update, or `None` if the ref was deleted.
    pub new: Option<ChangesetId>,
}

impl RefName {
    pub fn new(name: &str) -> Result<Self, PathError> {
        RepoPath::new(name)?;
        Ok(Self(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RefName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for RefName {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RefName({:?})", self.0)
    }
}

impl AsRef<str> for RefName {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for RefName {
    type Err = PathError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::new(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_branch_style_names() {
        for ok in ["main", "release/1.2", "release/v2/hotfix", "a.b-c_d"] {
            assert_eq!(RefName::new(ok).unwrap().as_str(), ok);
        }
    }

    #[test]
    fn rejects_unsafe_names() {
        for bad in ["", "/main", "main/", "a//b", ".", "..", "a/../b", "a\0b"] {
            assert!(RefName::new(bad).is_err(), "{bad:?}");
        }
        assert!(RefName::new(&"x".repeat(256)).is_err());
    }

    #[test]
    fn parses_displays_and_sorts() {
        let main: RefName = "main".parse().unwrap();
        assert_eq!(main.to_string(), "main");
        assert_eq!(format!("{main:?}"), "RefName(\"main\")");
        let mut names: Vec<RefName> = ["release/2", "main", "release/1"]
            .iter()
            .map(|s| s.parse().unwrap())
            .collect();
        names.sort();
        let sorted: Vec<&str> = names.iter().map(RefName::as_str).collect();
        assert_eq!(sorted, ["main", "release/1", "release/2"]);
    }
}
