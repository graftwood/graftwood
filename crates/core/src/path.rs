//! Repository paths and tree entry names (ADR 0007).
//!
//! Paths are UTF-8, `/`-separated and relative to the repository root. They
//! are stored exactly as given: no Unicode normalization and no case folding,
//! and ordering is bytewise on the UTF-8. Detecting names that collide on a
//! case-insensitive volume is the client's job at checkout.
//!
//! A [`Name`] is one path component, and a [`RepoPath`] is one or more
//! components. Both are validated on construction, so holding one means the
//! rules below already hold.
//!
//! Rejected: the empty path, empty components (leading, trailing or doubled
//! `/`), `.` and `..` components, NUL, components over [`MAX_NAME_LEN`] bytes
//! and paths over [`MAX_PATH_LEN`] bytes.

use std::borrow::Borrow;
use std::error::Error;
use std::fmt;
use std::str::FromStr;

/// Longest allowed path component, in bytes.
pub const MAX_NAME_LEN: usize = 255;

/// Longest allowed path, in bytes, separators included.
pub const MAX_PATH_LEN: usize = 4096;

/// Why a path or name was rejected.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PathError {
    /// The path or name was empty.
    Empty,
    /// A component was empty: a leading, trailing or doubled `/`.
    EmptyComponent,
    /// A component was `.`.
    CurrentDir,
    /// A component was `..`.
    ParentDir,
    /// The text contained a NUL byte.
    Nul,
    /// A single name contained `/`.
    Separator,
    /// A component was longer than [`MAX_NAME_LEN`].
    NameTooLong { len: usize },
    /// The path was longer than [`MAX_PATH_LEN`].
    PathTooLong { len: usize },
}

impl fmt::Display for PathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("path is empty"),
            Self::EmptyComponent => f.write_str("path has an empty component"),
            Self::CurrentDir => f.write_str("path has a `.` component"),
            Self::ParentDir => f.write_str("path has a `..` component"),
            Self::Nul => f.write_str("path contains a NUL byte"),
            Self::Separator => f.write_str("name contains `/`"),
            Self::NameTooLong { len } => {
                write!(f, "name is {len} bytes, the limit is {MAX_NAME_LEN}")
            }
            Self::PathTooLong { len } => {
                write!(f, "path is {len} bytes, the limit is {MAX_PATH_LEN}")
            }
        }
    }
}

impl Error for PathError {}

fn validate_name(name: &str) -> Result<(), PathError> {
    if name.is_empty() {
        return Err(PathError::EmptyComponent);
    }
    if name.contains('\0') {
        return Err(PathError::Nul);
    }
    if name.contains('/') {
        return Err(PathError::Separator);
    }
    match name {
        "." => return Err(PathError::CurrentDir),
        ".." => return Err(PathError::ParentDir),
        _ => {}
    }
    if name.len() > MAX_NAME_LEN {
        return Err(PathError::NameTooLong { len: name.len() });
    }
    Ok(())
}

/// One path component: a file, symlink or directory name.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Name(String);

impl Name {
    pub fn new(name: &str) -> Result<Self, PathError> {
        if name.is_empty() {
            return Err(PathError::Empty);
        }
        validate_name(name)?;
        Ok(Self(name.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for Name {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Name({:?})", self.0)
    }
}

impl AsRef<str> for Name {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl Borrow<str> for Name {
    fn borrow(&self) -> &str {
        &self.0
    }
}

impl FromStr for Name {
    type Err = PathError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::new(text)
    }
}

/// A non-empty path relative to the repository root.
#[derive(Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct RepoPath(String);

impl RepoPath {
    pub fn new(path: &str) -> Result<Self, PathError> {
        if path.is_empty() {
            return Err(PathError::Empty);
        }
        if path.len() > MAX_PATH_LEN {
            return Err(PathError::PathTooLong { len: path.len() });
        }
        for component in path.split('/') {
            validate_name(component)?;
        }
        Ok(Self(path.to_owned()))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }

    /// The components, root first. There is always at least one.
    pub fn components(&self) -> impl DoubleEndedIterator<Item = &str> {
        self.0.split('/')
    }

    /// Number of components, at least 1.
    pub fn depth(&self) -> usize {
        self.components().count()
    }

    /// The last component.
    pub fn file_name(&self) -> &str {
        self.0.rsplit('/').next().unwrap_or(&self.0)
    }

    /// The path without its last component, or `None` for a top-level path.
    pub fn parent(&self) -> Option<RepoPath> {
        self.0
            .rsplit_once('/')
            .map(|(parent, _)| RepoPath(parent.to_owned()))
    }

    /// This path with `name` appended.
    pub fn join(&self, name: &Name) -> Result<RepoPath, PathError> {
        let len = self.0.len() + 1 + name.as_str().len();
        if len > MAX_PATH_LEN {
            return Err(PathError::PathTooLong { len });
        }
        Ok(RepoPath(format!("{}/{}", self.0, name)))
    }
}

impl From<Name> for RepoPath {
    fn from(name: Name) -> Self {
        RepoPath(name.0)
    }
}

impl fmt::Display for RepoPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl fmt::Debug for RepoPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RepoPath({:?})", self.0)
    }
}

impl AsRef<str> for RepoPath {
    fn as_ref(&self) -> &str {
        &self.0
    }
}

impl FromStr for RepoPath {
    type Err = PathError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        Self::new(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn path(s: &str) -> RepoPath {
        RepoPath::new(s).unwrap()
    }

    #[test]
    fn accepts_ordinary_paths() {
        for ok in [
            "a",
            "a/b",
            "src/lib.rs",
            ".github/workflows/ci.yml",
            "..hidden",
            "a.b/..c/d..",
            "名前/ファイル",
            "emoji/📁",
            "with space/and\ttab",
            "back\\slash",
        ] {
            assert_eq!(path(ok).as_str(), ok);
        }
    }

    #[test]
    fn rejects_malformed_paths() {
        assert_eq!(RepoPath::new(""), Err(PathError::Empty));
        assert_eq!(RepoPath::new("/a"), Err(PathError::EmptyComponent));
        assert_eq!(RepoPath::new("a/"), Err(PathError::EmptyComponent));
        assert_eq!(RepoPath::new("a//b"), Err(PathError::EmptyComponent));
        assert_eq!(RepoPath::new("/"), Err(PathError::EmptyComponent));
        assert_eq!(RepoPath::new("."), Err(PathError::CurrentDir));
        assert_eq!(RepoPath::new("a/./b"), Err(PathError::CurrentDir));
        assert_eq!(RepoPath::new(".."), Err(PathError::ParentDir));
        assert_eq!(RepoPath::new("a/../b"), Err(PathError::ParentDir));
        assert_eq!(RepoPath::new("a\0b"), Err(PathError::Nul));
        assert_eq!(RepoPath::new("a/b\0"), Err(PathError::Nul));
    }

    #[test]
    fn enforces_length_limits() {
        let name = "x".repeat(MAX_NAME_LEN);
        assert!(RepoPath::new(&name).is_ok());
        assert_eq!(
            RepoPath::new(&format!("{name}x")),
            Err(PathError::NameTooLong {
                len: MAX_NAME_LEN + 1
            })
        );

        // 1365 two-byte components plus separators is 4094 bytes.
        let base = ["ab"; 1365].join("/");
        assert_eq!(base.len(), 4094);
        // Exactly at the limit is fine, one byte over is not.
        assert_eq!(MAX_PATH_LEN, 4096);
        assert!(RepoPath::new(&format!("{base}/c")).is_ok());
        assert_eq!(
            RepoPath::new(&format!("{base}/cd")),
            Err(PathError::PathTooLong { len: 4097 })
        );
    }

    #[test]
    fn name_rejects_separators_and_specials() {
        assert_eq!(Name::new(""), Err(PathError::Empty));
        assert_eq!(Name::new("a/b"), Err(PathError::Separator));
        assert_eq!(Name::new("/"), Err(PathError::Separator));
        assert_eq!(Name::new("."), Err(PathError::CurrentDir));
        assert_eq!(Name::new(".."), Err(PathError::ParentDir));
        assert_eq!(Name::new("a\0"), Err(PathError::Nul));
        assert!(Name::new("...").is_ok());
        assert!(Name::new(".git").is_ok());
    }

    #[test]
    fn no_normalization_or_case_folding() {
        // Precomposed and decomposed forms of the same letter stay distinct.
        let composed = path("\u{e9}");
        let decomposed = path("e\u{301}");
        assert_ne!(composed, decomposed);
        assert_ne!(path("README"), path("readme"));
    }

    #[test]
    fn ordering_is_bytewise() {
        let mut names = [path("b"), path("B"), path("a/b"), path("a"), path("a.b")];
        names.sort();
        let sorted: Vec<&str> = names.iter().map(RepoPath::as_str).collect();
        assert_eq!(sorted, ["B", "a", "a.b", "a/b", "b"]);
    }

    #[test]
    fn components_parent_and_file_name() {
        let p = path("a/b/c.txt");
        assert_eq!(p.components().collect::<Vec<_>>(), ["a", "b", "c.txt"]);
        assert_eq!(p.depth(), 3);
        assert_eq!(p.file_name(), "c.txt");
        assert_eq!(p.parent(), Some(path("a/b")));
        assert_eq!(path("a/b").parent(), Some(path("a")));
        assert_eq!(path("a").parent(), None);
        assert_eq!(path("a").file_name(), "a");
    }

    #[test]
    fn join_checks_the_limit() {
        let base = path("dir");
        let name = Name::new("file").unwrap();
        assert_eq!(base.join(&name).unwrap(), path("dir/file"));

        let long = ["abcdefghi"; MAX_PATH_LEN / 10].join("/");
        let long = RepoPath::new(&long).unwrap();
        let big_name = Name::new(&"n".repeat(MAX_NAME_LEN)).unwrap();
        assert!(matches!(
            long.join(&big_name),
            Err(PathError::PathTooLong { .. })
        ));
    }

    #[test]
    fn parses_from_str() {
        assert_eq!("a/b".parse::<RepoPath>().unwrap(), path("a/b"));
        assert!("a/../b".parse::<RepoPath>().is_err());
        assert_eq!("n".parse::<Name>().unwrap().as_str(), "n");
        let from_name: RepoPath = Name::new("n").unwrap().into();
        assert_eq!(from_name, path("n"));
    }
}
