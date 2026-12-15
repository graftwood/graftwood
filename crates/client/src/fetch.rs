//! Fetching what a working copy needs (task 5.2, ADR 0031).
//!
//! The client never tells the server what it already has. Starting from a
//! changeset's root tree it asks for the trees it lacks, one directory at a
//! time, then for the blobs it lacks. Every object is immutable and named by
//! its content, so an object already in the cache is never asked for again,
//! and a subtree that did not change between two versions has the same ID in
//! both and is fetched once. A [`Selector`] says which directories and files
//! are wanted, so a sparse checkout never asks for a tree outside what it
//! wants. Nothing here needs special support from the server.

use graftwood_core::{Blob, BlobId, ChangesetId, RepoId, RepoPath, Tree, TreeEntry, TreeId};
use graftwood_proto::FileEntry;

use crate::cache::DiskCache;
use crate::{Client, ClientError};

type Result<T> = std::result::Result<T, ClientError>;

/// Where objects come from: a server connection, or something standing in for
/// one in tests.
pub trait ObjectSource {
    fn root_tree(&mut self, repo: &RepoId, changeset: &ChangesetId) -> Result<Option<TreeId>>;
    fn tree(&mut self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>>;
    /// The blob's storage frame and the blob opened from it, checked against `id`.
    fn blob(&mut self, repo: &RepoId, id: &BlobId) -> Result<Option<(Vec<u8>, Blob)>>;
}

impl ObjectSource for Client {
    fn root_tree(&mut self, repo: &RepoId, changeset: &ChangesetId) -> Result<Option<TreeId>> {
        self.get_root_tree(repo, changeset)
    }

    fn tree(&mut self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>> {
        self.get_tree(repo, id)
    }

    fn blob(&mut self, repo: &RepoId, id: &BlobId) -> Result<Option<(Vec<u8>, Blob)>> {
        self.get_blob_frame(repo, id)
    }
}

/// Which parts of a tree are wanted.
pub trait Selector {
    /// Whether to look inside the directory at `path` (empty for the root).
    fn wants_dir(&self, path: &str) -> bool;
    /// Whether the file at `path` is wanted.
    fn wants_file(&self, path: &str) -> bool;
}

/// Everything.
pub struct All;

impl Selector for All {
    fn wants_dir(&self, _: &str) -> bool {
        true
    }

    fn wants_file(&self, _: &str) -> bool {
        true
    }
}

/// What a piece of fetching did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct FetchReport {
    pub trees_fetched: u64,
    pub trees_cached: u64,
    pub blobs_fetched: u64,
    pub blobs_cached: u64,
    /// Bytes of blob frames received from the server.
    pub bytes_fetched: u64,
}

impl FetchReport {
    pub fn merge(&mut self, other: FetchReport) {
        self.trees_fetched += other.trees_fetched;
        self.trees_cached += other.trees_cached;
        self.blobs_fetched += other.blobs_fetched;
        self.blobs_cached += other.blobs_cached;
        self.bytes_fetched += other.bytes_fetched;
    }
}

fn not_found(what: &str, id: impl std::fmt::Display) -> ClientError {
    ClientError::NotFound(format!("the server has no {what} {id}"))
}

/// A repository on a server, read through a local cache.
pub struct Remote<'a, S> {
    pub source: &'a mut S,
    pub cache: &'a DiskCache,
    pub repo: RepoId,
    pub report: FetchReport,
}

impl<'a, S: ObjectSource> Remote<'a, S> {
    pub fn new(source: &'a mut S, cache: &'a DiskCache, repo: RepoId) -> Self {
        Self {
            source,
            cache,
            repo,
            report: FetchReport::default(),
        }
    }

    pub fn root_tree(&mut self, changeset: &ChangesetId) -> Result<TreeId> {
        self.source
            .root_tree(&self.repo, changeset)?
            .ok_or_else(|| not_found("changeset", changeset))
    }

    /// A tree, from the cache or else the server. Whatever the server sends
    /// is checked against the ID asked for before it is used or kept.
    pub fn tree(&mut self, id: &TreeId) -> Result<Tree> {
        if let Some(tree) = self.cache.get_tree(id) {
            self.report.trees_cached += 1;
            return Ok(tree);
        }
        let tree = self
            .source
            .tree(&self.repo, id)?
            .ok_or_else(|| not_found("tree", id))?;
        if tree.id() != *id {
            return Err(ClientError::Protocol(format!(
                "the server sent a tree that is not {id}"
            )));
        }
        // A cache that cannot be written (disk full, say) must not stop work.
        let _ = self.cache.put_tree(&tree);
        self.report.trees_fetched += 1;
        Ok(tree)
    }

    /// A blob's content, from the cache or else the server.
    pub fn blob(&mut self, id: &BlobId) -> Result<Blob> {
        if let Some(blob) = self.cache.get_blob(id) {
            self.report.blobs_cached += 1;
            return Ok(blob);
        }
        let (frame, blob) = self
            .source
            .blob(&self.repo, id)?
            .ok_or_else(|| not_found("blob", id))?;
        let _ = self.cache.put_blob_frame(id, &frame);
        self.report.blobs_fetched += 1;
        self.report.bytes_fetched += frame.len() as u64;
        Ok(blob)
    }

    /// Make sure every blob in `ids` is in the cache, fetching the ones that
    /// are not. Blobs too big for the cache are fetched and dropped, since
    /// they cannot be kept: use [`blob`](Self::blob) when the content is needed.
    pub fn fetch_blobs(&mut self, ids: &[BlobId]) -> Result<()> {
        for id in ids {
            if !self.cache.contains_blob(id) {
                self.blob(id)?;
            }
        }
        Ok(())
    }

    /// The files wanted by `selector` under `root`, with their paths, in tree
    /// order. Every tree that had to be looked at is now cached, and no tree
    /// outside the wanted directories was requested.
    pub fn list_files(
        &mut self,
        root: &TreeId,
        selector: &dyn Selector,
    ) -> Result<Vec<(RepoPath, FileEntry)>> {
        let mut files = Vec::new();
        if selector.wants_dir("") {
            self.walk(root, "", selector, &mut files)?;
        }
        Ok(files)
    }

    fn walk(
        &mut self,
        id: &TreeId,
        prefix: &str,
        selector: &dyn Selector,
        out: &mut Vec<(RepoPath, FileEntry)>,
    ) -> Result<()> {
        let tree = self.tree(id)?;
        for (name, entry) in tree.iter() {
            let path = format!("{prefix}{name}");
            match entry {
                TreeEntry::File { blob, mode } => {
                    if selector.wants_file(&path) {
                        let path = RepoPath::new(&path).map_err(|e| {
                            ClientError::Protocol(format!("bad path in a tree: {e}"))
                        })?;
                        out.push((
                            path,
                            FileEntry {
                                blob: *blob,
                                mode: *mode,
                            },
                        ));
                    }
                }
                TreeEntry::Dir(sub) => {
                    if selector.wants_dir(&path) {
                        self.walk(sub, &format!("{path}/"), selector, out)?;
                    }
                }
            }
        }
        Ok(())
    }

    /// Everything wanted at `changeset`: its trees, then the blobs of the
    /// wanted files. Returns the files.
    pub fn fetch_changeset(
        &mut self,
        changeset: &ChangesetId,
        selector: &dyn Selector,
    ) -> Result<Vec<(RepoPath, FileEntry)>> {
        let root = self.root_tree(changeset)?;
        let files = self.list_files(&root, selector)?;
        let blobs: Vec<BlobId> = files.iter().map(|(_, f)| f.blob).collect();
        self.fetch_blobs(&blobs)?;
        Ok(files)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::{BTreeMap, HashMap};

    use graftwood_core::{FileMode, Name};

    use super::*;

    /// A repository held in memory that records what it is asked for.
    #[derive(Default)]
    pub struct Mock {
        pub trees: HashMap<TreeId, Tree>,
        pub blobs: HashMap<BlobId, Vec<u8>>,
        pub roots: HashMap<ChangesetId, TreeId>,
        pub log: Vec<String>,
        /// Answer tree requests with some other tree.
        pub lie_about_trees: bool,
        /// Answer blob requests with some other blob's frame.
        pub lie_about_blobs: bool,
    }

    impl Mock {
        /// Add a version of the repository made of `files`, returning the
        /// changeset naming it.
        pub fn add(&mut self, tag: u8, files: &[(&str, &str)]) -> ChangesetId {
            let entries: Vec<(&str, &str, FileMode)> = files
                .iter()
                .map(|(p, c)| (*p, *c, FileMode::Regular))
                .collect();
            self.add_entries(tag, &entries)
        }

        /// Like [`add`](Self::add), with a mode for each file.
        pub fn add_entries(&mut self, tag: u8, files: &[(&str, &str, FileMode)]) -> ChangesetId {
            #[derive(Default)]
            struct Dir {
                files: BTreeMap<String, (BlobId, FileMode)>,
                dirs: BTreeMap<String, Dir>,
            }
            let mut root = Dir::default();
            for (path, content, mode) in files {
                let blob = Blob::new(content.as_bytes().to_vec()).unwrap();
                self.blobs.insert(
                    blob.id(),
                    graftwood_core::frame::encode(blob.content()).unwrap(),
                );
                let mut parts: Vec<&str> = path.split('/').collect();
                let name = parts.pop().unwrap();
                let mut dir = &mut root;
                for part in parts {
                    dir = dir.dirs.entry(part.to_owned()).or_default();
                }
                dir.files.insert(name.to_owned(), (blob.id(), *mode));
            }
            fn store(mock: &mut Mock, dir: &Dir) -> TreeId {
                let mut tree = Tree::new();
                for (name, (blob, mode)) in &dir.files {
                    tree.insert(
                        Name::new(name).unwrap(),
                        TreeEntry::File {
                            blob: *blob,
                            mode: *mode,
                        },
                    );
                }
                for (name, sub) in &dir.dirs {
                    let id = store(mock, sub);
                    tree.insert(Name::new(name).unwrap(), TreeEntry::Dir(id));
                }
                let id = tree.id();
                mock.trees.insert(id, tree);
                id
            }
            let root_id = store(self, &root);
            let changeset = ChangesetId::from_bytes([tag; 32]);
            self.roots.insert(changeset, root_id);
            changeset
        }

        pub fn requests(&self) -> usize {
            self.log.len()
        }
    }

    impl ObjectSource for Mock {
        fn root_tree(&mut self, _: &RepoId, changeset: &ChangesetId) -> Result<Option<TreeId>> {
            self.log.push(format!("root {}", &changeset.to_hex()[..4]));
            Ok(self.roots.get(changeset).copied())
        }

        fn tree(&mut self, _: &RepoId, id: &TreeId) -> Result<Option<Tree>> {
            self.log.push(format!("tree {}", &id.to_hex()[..8]));
            if self.lie_about_trees {
                return Ok(self.trees.values().find(|t| t.id() != *id).cloned());
            }
            Ok(self.trees.get(id).cloned())
        }

        fn blob(&mut self, _: &RepoId, id: &BlobId) -> Result<Option<(Vec<u8>, Blob)>> {
            self.log.push(format!("blob {}", &id.to_hex()[..8]));
            let frame = if self.lie_about_blobs {
                self.blobs
                    .iter()
                    .find(|(k, _)| *k != id)
                    .map(|(_, f)| f.clone())
            } else {
                self.blobs.get(id).cloned()
            };
            match frame {
                None => Ok(None),
                Some(frame) => {
                    let blob =
                        graftwood_core::integrity::open_blob_frame(id, &frame).map_err(|e| {
                            ClientError::Protocol(format!("the server sent a damaged blob: {e}"))
                        })?;
                    Ok(Some((frame, blob)))
                }
            }
        }
    }

    fn repo() -> RepoId {
        RepoId::new("fetch").unwrap()
    }

    fn base_files() -> Vec<(&'static str, &'static str)> {
        vec![
            ("README.md", "readme"),
            ("src/lib.rs", "lib"),
            ("src/util/mod.rs", "util"),
            ("docs/guide.md", "guide"),
            ("docs/api/index.md", "index"),
        ]
    }

    #[test]
    fn everything_is_fetched_once_and_then_nothing_is() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::open(dir.path(), 1 << 20).unwrap();
        let mut mock = Mock::default();
        let v1 = mock.add(1, &base_files());

        let mut remote = Remote::new(&mut mock, &cache, repo());
        let files = remote.fetch_changeset(&v1, &All).unwrap();
        assert_eq!(files.len(), 5);
        let report = remote.report;
        assert_eq!(
            (report.trees_fetched, report.blobs_fetched),
            (5, 5),
            "root, src, src/util, docs, docs/api"
        );
        let asked = mock.requests();
        assert_eq!(asked, 1 + 5 + 5, "the root, each tree, each blob");

        // Again, with everything cached: only the root tree lookup remains,
        // which is a question about a changeset, not an object.
        let mut remote = Remote::new(&mut mock, &cache, repo());
        remote.fetch_changeset(&v1, &All).unwrap();
        assert_eq!(remote.report.trees_fetched + remote.report.blobs_fetched, 0);
        assert_eq!(mock.requests() - asked, 1);
    }

    #[test]
    fn a_new_version_costs_only_what_changed() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::open(dir.path(), 1 << 20).unwrap();
        let mut mock = Mock::default();
        let v1 = mock.add(1, &base_files());
        let mut files = base_files();
        files[2] = ("src/util/mod.rs", "util, edited");
        let v2 = mock.add(2, &files);

        Remote::new(&mut mock, &cache, repo())
            .fetch_changeset(&v1, &All)
            .unwrap();
        let before = mock.requests();
        let mut remote = Remote::new(&mut mock, &cache, repo());
        remote.fetch_changeset(&v2, &All).unwrap();
        // The edit changed src/util, src and the root: three trees and one
        // blob. docs and everything else is the same object as before.
        assert_eq!(
            (remote.report.trees_fetched, remote.report.blobs_fetched),
            (3, 1)
        );
        assert_eq!(mock.requests() - before, 1 + 3 + 1);
    }

    struct Only(&'static str);

    impl Selector for Only {
        fn wants_dir(&self, path: &str) -> bool {
            path.is_empty()
                || path == self.0
                || path.starts_with(&format!("{}/", self.0))
                || self.0.starts_with(&format!("{path}/"))
        }

        fn wants_file(&self, path: &str) -> bool {
            path.starts_with(&format!("{}/", self.0))
        }
    }

    #[test]
    fn a_selector_keeps_unwanted_trees_and_blobs_from_being_requested() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::open(dir.path(), 1 << 20).unwrap();
        let mut mock = Mock::default();
        let v1 = mock.add(1, &base_files());
        let docs_ids: Vec<String> = {
            let root = mock.trees[&mock.roots[&v1]].clone();
            let Some(TreeEntry::Dir(docs)) = root.get("docs").cloned() else {
                panic!()
            };
            let api = match mock.trees[&docs].get("api") {
                Some(TreeEntry::Dir(a)) => *a,
                _ => panic!(),
            };
            vec![docs.to_hex()[..8].into(), api.to_hex()[..8].into()]
        };

        let mut remote = Remote::new(&mut mock, &cache, repo());
        let files = remote.fetch_changeset(&v1, &Only("src")).unwrap();
        let names: Vec<String> = files.iter().map(|(p, _)| p.to_string()).collect();
        assert_eq!(names, ["src/lib.rs", "src/util/mod.rs"]);
        assert_eq!(remote.report.blobs_fetched, 2);
        for entry in &mock.log {
            for docs in &docs_ids {
                assert!(
                    !entry.contains(docs),
                    "asked for something under docs: {entry}"
                );
            }
        }
        // Three trees: the root, src and src/util.
        assert_eq!(mock.log.iter().filter(|l| l.starts_with("tree")).count(), 3);
    }

    #[test]
    fn a_tree_that_is_not_the_one_asked_for_is_refused_and_not_cached() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::open(dir.path(), 1 << 20).unwrap();
        let mut mock = Mock::default();
        let v1 = mock.add(1, &base_files());
        mock.lie_about_trees = true;
        let err = Remote::new(&mut mock, &cache, repo())
            .fetch_changeset(&v1, &All)
            .unwrap_err();
        assert!(matches!(err, ClientError::Protocol(_)), "{err}");
        assert_eq!(cache.stats().entries, 0);
    }

    #[test]
    fn a_blob_that_is_not_the_one_asked_for_is_refused_and_not_cached() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::open(dir.path(), 1 << 20).unwrap();
        let mut mock = Mock::default();
        let v1 = mock.add(1, &base_files());
        mock.lie_about_blobs = true;
        let err = Remote::new(&mut mock, &cache, repo())
            .fetch_changeset(&v1, &All)
            .unwrap_err();
        assert!(matches!(err, ClientError::Protocol(_)), "{err}");
        assert_eq!(cache.stats().entries, 5, "only the trees were cached");
    }

    #[test]
    fn missing_objects_and_changesets_are_not_found() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::open(dir.path(), 1 << 20).unwrap();
        let mut mock = Mock::default();
        let ghost = ChangesetId::from_bytes([9; 32]);
        let err = Remote::new(&mut mock, &cache, repo())
            .fetch_changeset(&ghost, &All)
            .unwrap_err();
        assert!(matches!(err, ClientError::NotFound(_)), "{err}");

        let v1 = mock.add(1, &base_files());
        mock.blobs.clear();
        let err = Remote::new(&mut mock, &cache, repo())
            .fetch_changeset(&v1, &All)
            .unwrap_err();
        assert!(matches!(err, ClientError::NotFound(m) if m.contains("blob")));
    }

    #[test]
    fn a_blob_too_big_for_the_cache_is_still_returned() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::open(dir.path(), 4_000).unwrap();
        let mut mock = Mock::default();
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let big: String = (0..5000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                char::from(b'a' + (state % 26) as u8)
            })
            .collect();
        let v1 = mock.add(1, &[("big.txt", big.as_str()), ("small.txt", "s")]);
        let mut remote = Remote::new(&mut mock, &cache, repo());
        let files = remote.fetch_changeset(&v1, &All).unwrap();
        let big_id = files
            .iter()
            .find(|(p, _)| p.as_str() == "big.txt")
            .unwrap()
            .1
            .blob;
        let content = remote.blob(&big_id).unwrap();
        assert_eq!(content.content(), big.as_bytes());
        assert!(!cache.contains_blob(&big_id));
    }
}
