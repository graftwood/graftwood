//! Reading blobs for import (ADR 0069, task 10.7).

use std::collections::HashMap;

use graftwood_core::BlobId;
use graftwood_store::GitOid;

use crate::GitError;
use crate::reader::{CatFile, GitRepository};

/// A blob read from git and named the graftwood way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FetchedBlob {
    /// The content-addressed ID the server will store it under.
    pub id: BlobId,
    /// The content, or `None` when the same git blob was fetched before.
    pub content: Option<Vec<u8>>,
}

/// Reads blobs through one `git cat-file --batch`, deduplicating by git object
/// ID and refusing anything over the server's limit.
pub struct BlobReader {
    cat: CatFile,
    max_bytes: u64,
    seen: HashMap<GitOid, BlobId>,
}

impl BlobReader {
    /// Open a reader for `repo`, refusing blobs over `max_bytes`.
    pub fn open(repo: &GitRepository, max_bytes: u64) -> Result<Self, GitError> {
        Ok(Self {
            cat: CatFile::open(repo.path())?,
            max_bytes,
            seen: HashMap::new(),
        })
    }

    /// Fetch a blob. The first fetch of an object returns its content; later
    /// fetches return the same ID with no content, so it is uploaded once.
    pub fn fetch(&mut self, oid: &GitOid) -> Result<FetchedBlob, GitError> {
        if let Some(id) = self.seen.get(oid) {
            return Ok(FetchedBlob {
                id: *id,
                content: None,
            });
        }
        let content = self.cat.read_blob(oid, self.max_bytes)?;
        let id = BlobId::of(&content);
        self.seen.insert(*oid, id);
        Ok(FetchedBlob {
            id,
            content: Some(content),
        })
    }

    /// How many distinct git blobs have been fetched.
    pub fn fetched(&self) -> usize {
        self.seen.len()
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use graftwood_core::BlobId;
    use tempfile::TempDir;

    use super::*;

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn init() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        git(dir.path(), &["config", "user.name", "Importer Test"]);
        git(dir.path(), &["config", "user.email", "import@example.com"]);
        git(dir.path(), &["config", "commit.gpgsign", "false"]);
        dir
    }

    fn blob_oid(dir: &Path, path: &str) -> GitOid {
        GitOid::from_hex(&git(dir, &["rev-parse", &format!("HEAD:{path}")])).unwrap()
    }

    fn commit(dir: &Path) {
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", "commit"]);
    }

    #[test]
    fn identical_content_is_read_once_and_hashes_the_same() {
        let dir = init();
        fs::write(dir.path().join("a.txt"), "same\n").unwrap();
        fs::write(dir.path().join("b.txt"), "same\n").unwrap();
        commit(dir.path());
        let a = blob_oid(dir.path(), "a.txt");
        let b = blob_oid(dir.path(), "b.txt");
        assert_eq!(a, b, "git already deduplicates identical content");

        let repo = GitRepository::open(dir.path()).unwrap();
        let mut reader = BlobReader::open(&repo, 1_000_000).unwrap();
        let first = reader.fetch(&a).unwrap();
        assert_eq!(first.content.as_deref(), Some(&b"same\n"[..]));
        assert_eq!(first.id, BlobId::of(b"same\n"));
        let second = reader.fetch(&b).unwrap();
        assert_eq!(second.id, first.id);
        assert!(second.content.is_none());
        assert_eq!(reader.fetched(), 1);
    }

    #[test]
    fn different_content_gets_different_ids() {
        let dir = init();
        fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        fs::write(dir.path().join("b.txt"), "two\n").unwrap();
        commit(dir.path());

        let repo = GitRepository::open(dir.path()).unwrap();
        let mut reader = BlobReader::open(&repo, 1_000_000).unwrap();
        let a = reader.fetch(&blob_oid(dir.path(), "a.txt")).unwrap();
        let b = reader.fetch(&blob_oid(dir.path(), "b.txt")).unwrap();
        assert_ne!(a.id, b.id);
        assert_eq!(a.id, BlobId::of(b"one\n"));
        assert_eq!(b.id, BlobId::of(b"two\n"));
    }

    #[test]
    fn an_oversized_blob_is_refused_and_the_stream_stays_usable() {
        let dir = init();
        fs::write(dir.path().join("big.txt"), "x".repeat(100)).unwrap();
        fs::write(dir.path().join("small.txt"), "ok\n").unwrap();
        commit(dir.path());

        let repo = GitRepository::open(dir.path()).unwrap();
        let mut reader = BlobReader::open(&repo, 10).unwrap();
        let err = reader.fetch(&blob_oid(dir.path(), "big.txt")).unwrap_err();
        match err {
            GitError::BlobTooLarge { size, limit, .. } => {
                assert_eq!(size, 100);
                assert_eq!(limit, 10);
            }
            other => panic!("expected BlobTooLarge, got {other}"),
        }
        let small = reader.fetch(&blob_oid(dir.path(), "small.txt")).unwrap();
        assert_eq!(small.content.as_deref(), Some(&b"ok\n"[..]));
        assert_eq!(reader.fetched(), 1);
    }

    #[test]
    fn a_symlink_is_its_target_bytes() {
        let dir = init();
        std::os::unix::fs::symlink("a.txt", dir.path().join("link")).unwrap();
        fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        commit(dir.path());

        let repo = GitRepository::open(dir.path()).unwrap();
        let mut reader = BlobReader::open(&repo, 1_000_000).unwrap();
        let link = reader.fetch(&blob_oid(dir.path(), "link")).unwrap();
        assert_eq!(link.id, BlobId::of(b"a.txt"));
        assert_eq!(link.content.as_deref(), Some(&b"a.txt"[..]));
    }
}
