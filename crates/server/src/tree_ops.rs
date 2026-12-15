//! Applying changes to trees, and reading trees back (ADR 0015).
//!
//! A changeset stores only the paths it touches. The full directory tree at a
//! changeset is rebuilt by applying those changes to the tree at its first
//! parent. Trees are immutable and shared: applying a change rewrites only the
//! directories on the path to it, and every untouched subtree keeps its ID.
//!
//! The rules, per name at each directory level, where a change at exactly that
//! name is its "leaf" and changes beneath it are "nested":
//!
//! - an upsert leaf sets the entry to that file, replacing whatever was there,
//!   file, symlink or whole directory;
//! - a delete leaf removes the entry (a directory goes with everything in it),
//!   and fails if there is nothing there;
//! - nested changes need a directory. If the entry is a file the change fails,
//!   unless a delete leaf on the same name removed it first, which is how a
//!   file is replaced by a directory;
//! - an upsert leaf together with nested changes under it is contradictory;
//! - a directory left empty disappears, since trees record no empty
//!   directories.

use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use graftwood_core::{Change, ChangesetId, Name, RepoId, RepoPath, Tree, TreeEntry, TreeId};
use graftwood_store::{BlobStore, DerivedStore, MetaStore};

use crate::{Server, ServerError};

pub use graftwood_proto::FileEntry;

/// Why a set of changes cannot be applied to a tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChangeError {
    /// A delete names a path that does not exist.
    MissingPath(RepoPath),
    /// A change needs a directory at this path, but there is a file.
    NotADirectory(RepoPath),
    /// An upsert and changes beneath the same path contradict each other.
    FileAndDirectory(RepoPath),
    /// Two changes name the same path.
    DuplicatePath(RepoPath),
}

impl fmt::Display for ChangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingPath(p) => write!(f, "cannot delete {p}: it does not exist"),
            Self::NotADirectory(p) => {
                write!(f, "{p} is a file, but a change needs a directory there")
            }
            Self::FileAndDirectory(p) => {
                write!(f, "{p} is set to a file and also has changes beneath it")
            }
            Self::DuplicatePath(p) => write!(f, "{p} is changed twice"),
        }
    }
}

impl Error for ChangeError {}

fn path_of(text: &str) -> RepoPath {
    RepoPath::new(text).expect("paths built from valid names are valid")
}

/// The changes arranged by path component, so each directory is rewritten
/// once however many changes fall under it.
#[derive(Default)]
struct Node<'a> {
    leaf: Option<&'a Change>,
    children: BTreeMap<&'a str, Node<'a>>,
}

fn build_trie(changes: &[Change]) -> Result<Node<'_>, ChangeError> {
    let mut root = Node::default();
    for change in changes {
        let mut node = &mut root;
        for component in change.path().components() {
            node = node.children.entry(component).or_default();
        }
        if node.leaf.replace(change).is_some() {
            return Err(ChangeError::DuplicatePath(change.path().clone()));
        }
    }
    Ok(root)
}

const ROOT_TREE_KIND: &str = "root-tree";
const ROOT_TREE_VERSION: u32 = 1;

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// Load a tree that must exist. A tree that is referenced but missing
    /// means the store is damaged.
    pub(crate) fn load_tree(&self, repo: &RepoId, id: &TreeId) -> Result<Tree, ServerError> {
        graftwood_store::TreeStore::get_tree(self.meta(), repo, id)?
            .ok_or(ServerError::MissingTree(*id))
    }

    /// The ID of the empty tree, stored if it is not already.
    pub fn empty_tree(&self, repo: &RepoId) -> Result<TreeId, ServerError> {
        Ok(graftwood_store::TreeStore::put_tree(
            self.meta(),
            repo,
            &Tree::new(),
        )?)
    }

    /// Apply `changes` to the tree `base` (`None` for the empty tree) and
    /// return the new root. See the module documentation for the rules.
    pub fn apply_changes(
        &self,
        repo: &RepoId,
        base: Option<TreeId>,
        changes: &[Change],
    ) -> Result<TreeId, ServerError> {
        let trie = build_trie(changes).map_err(ServerError::InvalidChange)?;
        match self.apply_node(repo, base, &trie, "")? {
            Some(root) => Ok(root),
            None => self.empty_tree(repo),
        }
    }

    fn apply_node(
        &self,
        repo: &RepoId,
        base: Option<TreeId>,
        node: &Node<'_>,
        prefix: &str,
    ) -> Result<Option<TreeId>, ServerError> {
        let mut tree = match base {
            Some(id) => self.load_tree(repo, &id)?,
            None => Tree::new(),
        };
        for (name, child) in &node.children {
            let path = format!("{prefix}{name}");
            let mut current = tree.get(name).copied();

            match child.leaf {
                Some(Change::Delete { .. }) => {
                    if current.is_none() {
                        return Err(ServerError::InvalidChange(ChangeError::MissingPath(
                            path_of(&path),
                        )));
                    }
                    current = None;
                }
                Some(Change::Upsert { blob, mode, .. }) => {
                    current = Some(TreeEntry::File {
                        blob: *blob,
                        mode: *mode,
                    });
                }
                None => {}
            }

            if !child.children.is_empty() {
                if matches!(child.leaf, Some(Change::Upsert { .. })) {
                    return Err(ServerError::InvalidChange(ChangeError::FileAndDirectory(
                        path_of(&path),
                    )));
                }
                let sub_base = match current {
                    Some(TreeEntry::Dir(id)) => Some(id),
                    None => None,
                    Some(TreeEntry::File { .. }) => {
                        return Err(ServerError::InvalidChange(ChangeError::NotADirectory(
                            path_of(&path),
                        )));
                    }
                };
                current = self
                    .apply_node(repo, sub_base, child, &format!("{path}/"))?
                    .map(TreeEntry::Dir);
            }

            let key = Name::new(name).expect("names in a trie come from valid paths");
            match current {
                Some(entry) => {
                    tree.insert(key, entry);
                }
                None => {
                    tree.remove(name);
                }
            }
        }
        if tree.is_empty() {
            Ok(None)
        } else {
            Ok(Some(graftwood_store::TreeStore::put_tree(
                self.meta(),
                repo,
                &tree,
            )?))
        }
    }

    /// The root tree at a changeset: the files as they are after it.
    ///
    /// Built by applying each changeset's changes to its first parent's tree,
    /// walking back to the nearest changeset whose tree is already cached (or
    /// to the root of history) and forward again. Every tree computed on the
    /// way is cached, so a long history is walked once.
    pub fn tree_at(&self, repo: &RepoId, id: &ChangesetId) -> Result<TreeId, ServerError> {
        let mut pending = Vec::new();
        let mut cursor = *id;
        let mut base = loop {
            if let Some(root) = self.cached_root(repo, &cursor)? {
                break Some(root);
            }
            let changeset = self.changeset(repo, &cursor)?;
            let parent = changeset.first_parent().copied();
            pending.push((cursor, changeset));
            match parent {
                Some(parent) => cursor = parent,
                None => break None,
            }
        };

        for (changeset_id, changeset) in pending.into_iter().rev() {
            let root = self.apply_changes(repo, base, changeset.changes())?;
            self.cache_root(repo, &changeset_id, &root)?;
            base = Some(root);
        }
        match base {
            Some(root) => Ok(root),
            // `id` has no changes and no parent chain only if it is a root
            // with nothing in it, which the loop above has already handled.
            None => self.empty_tree(repo),
        }
    }

    pub(crate) fn cached_root(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<Option<TreeId>, ServerError> {
        let Some(bytes) =
            DerivedStore::get(self.meta(), repo, ROOT_TREE_KIND, ROOT_TREE_VERSION, id)?
        else {
            return Ok(None);
        };
        let array = <[u8; 32]>::try_from(bytes.as_slice()).map_err(|_| {
            ServerError::Store(graftwood_store::StoreError::backend_msg(format!(
                "cached tree for {id} has {} bytes, expected 32",
                bytes.len()
            )))
        })?;
        Ok(Some(TreeId::from_bytes(array)))
    }

    pub(crate) fn cache_root(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
        root: &TreeId,
    ) -> Result<(), ServerError> {
        Ok(DerivedStore::put(
            self.meta(),
            repo,
            ROOT_TREE_KIND,
            ROOT_TREE_VERSION,
            id,
            root.as_bytes(),
        )?)
    }

    /// Every file under `root`, with its path, sorted by path.
    pub fn files_in(
        &self,
        repo: &RepoId,
        root: Option<TreeId>,
    ) -> Result<Vec<(RepoPath, FileEntry)>, ServerError> {
        let mut files = Vec::new();
        if let Some(root) = root {
            self.collect_files(repo, &root, "", &mut files)?;
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(files)
    }

    pub(crate) fn collect_files(
        &self,
        repo: &RepoId,
        tree: &TreeId,
        prefix: &str,
        out: &mut Vec<(RepoPath, FileEntry)>,
    ) -> Result<(), ServerError> {
        for (name, entry) in self.load_tree(repo, tree)?.iter() {
            let path = format!("{prefix}{name}");
            match entry {
                TreeEntry::File { blob, mode } => out.push((
                    path_of(&path),
                    FileEntry {
                        blob: *blob,
                        mode: *mode,
                    },
                )),
                TreeEntry::Dir(sub) => self.collect_files(repo, sub, &format!("{path}/"), out)?,
            }
        }
        Ok(())
    }

    /// The file at `path` in the tree of changeset `id`, or `None` if there is
    /// no file there (nothing, or a directory).
    pub fn file_at(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
        path: &RepoPath,
    ) -> Result<Option<FileEntry>, ServerError> {
        let mut tree = self.tree_at(repo, id)?;
        let mut components = path.components().peekable();
        while let Some(component) = components.next() {
            match self.load_tree(repo, &tree)?.get(component) {
                Some(TreeEntry::Dir(sub)) if components.peek().is_some() => tree = *sub,
                Some(TreeEntry::File { blob, mode }) if components.peek().is_none() => {
                    return Ok(Some(FileEntry {
                        blob: *blob,
                        mode: *mode,
                    }));
                }
                _ => return Ok(None),
            }
        }
        Ok(None)
    }

    /// Every file at a changeset.
    pub fn files_at(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<Vec<(RepoPath, FileEntry)>, ServerError> {
        let root = self.tree_at(repo, id)?;
        self.files_in(repo, Some(root))
    }
}

#[cfg(test)]
mod tests {
    use graftwood_core::FileMode;

    use super::*;
    use crate::InMemoryServer;
    use crate::testutil::*;

    fn err_of(result: Result<TreeId, ServerError>) -> ChangeError {
        match result {
            Err(ServerError::InvalidChange(err)) => err,
            other => panic!("expected a change error, got {other:?}"),
        }
    }

    #[test]
    fn a_root_changeset_builds_nested_directories() {
        let server = InMemoryServer::in_memory();
        let root = commit_raw(
            &server,
            &[],
            vec![
                file("README.md", "readme"),
                file("src/lib.rs", "lib"),
                file("src/util/mod.rs", "util"),
                file("docs/guide/intro.md", "intro"),
            ],
            "root",
        );
        let files: Vec<(String, FileEntry)> = listing(&server, &root);
        let expected: Vec<(String, FileEntry)> = vec![
            ("README.md".into(), entry("readme")),
            ("docs/guide/intro.md".into(), entry("intro")),
            ("src/lib.rs".into(), entry("lib")),
            ("src/util/mod.rs".into(), entry("util")),
        ];
        assert_eq!(files, expected);
    }

    #[test]
    fn unchanged_subtrees_keep_their_ids() {
        let server = InMemoryServer::in_memory();
        let first = commit_raw(
            &server,
            &[],
            vec![
                file("big/a.txt", "a"),
                file("big/b.txt", "b"),
                file("small.txt", "1"),
            ],
            "first",
        );
        let second = commit_raw(&server, &[first], vec![file("small.txt", "2")], "second");

        let load = |id| {
            let root = server.tree_at(&repo(), id).unwrap();
            server.load_tree(&repo(), &root).unwrap()
        };
        let (a, b) = (load(&first), load(&second));
        assert_eq!(
            a.get("big"),
            b.get("big"),
            "the untouched directory is shared"
        );
        assert_ne!(a.get("small.txt"), b.get("small.txt"));
        assert_ne!(
            server.tree_at(&repo(), &first).unwrap(),
            server.tree_at(&repo(), &second).unwrap()
        );
    }

    #[test]
    fn upserts_replace_and_modes_are_part_of_the_tree() {
        let server = InMemoryServer::in_memory();
        let first = commit_raw(&server, &[], vec![file("run.sh", "#!/bin/sh")], "first");
        let exec = commit_raw(
            &server,
            &[first],
            vec![file_with_mode("run.sh", "#!/bin/sh", FileMode::Executable)],
            "exec",
        );
        let link = commit_raw(
            &server,
            &[exec],
            vec![file_with_mode("link", "run.sh", FileMode::Symlink)],
            "link",
        );
        let files = server.files_at(&repo(), &link).unwrap();
        assert_eq!(files[0].0.as_str(), "link");
        assert_eq!(files[0].1.mode, FileMode::Symlink);
        assert_eq!(files[1].1.mode, FileMode::Executable);
        assert_ne!(
            server.tree_at(&repo(), &first).unwrap(),
            server.tree_at(&repo(), &exec).unwrap()
        );
    }

    #[test]
    fn deleting_a_file_and_emptying_a_directory() {
        let server = InMemoryServer::in_memory();
        let first = commit_raw(
            &server,
            &[],
            vec![
                file("a/only.txt", "x"),
                file("b/one.txt", "1"),
                file("b/two.txt", "2"),
            ],
            "first",
        );
        let second = commit_raw(
            &server,
            &[first],
            vec![delete("a/only.txt"), delete("b/one.txt")],
            "second",
        );
        let files = listing(&server, &second);
        let paths: Vec<&str> = files.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(
            paths,
            ["b/two.txt"],
            "directory `a` vanished with its last file"
        );
    }

    #[test]
    fn deleting_a_directory_removes_everything_in_it() {
        let server = InMemoryServer::in_memory();
        let first = commit_raw(
            &server,
            &[],
            vec![file("d/x", "x"), file("d/sub/y", "y"), file("keep", "k")],
            "first",
        );
        let second = commit_raw(&server, &[first], vec![delete("d")], "second");
        let paths: Vec<String> = listing(&server, &second)
            .into_iter()
            .map(|(p, _)| p)
            .collect();
        assert_eq!(paths, ["keep"]);
    }

    #[test]
    fn a_file_can_become_a_directory_and_back() {
        let server = InMemoryServer::in_memory();
        let first = commit_raw(&server, &[], vec![file("a", "was a file")], "first");

        // File to directory: delete the file, create things beneath it.
        let dir = commit_raw(
            &server,
            &[first],
            vec![delete("a"), file("a/b", "inside")],
            "dir",
        );
        let paths: Vec<String> = listing(&server, &dir).into_iter().map(|(p, _)| p).collect();
        assert_eq!(paths, ["a/b"]);

        // Directory to file: an upsert replaces the whole directory.
        let back = commit_raw(&server, &[dir], vec![file("a", "a file again")], "back");
        assert_eq!(
            listing(&server, &back),
            [("a".to_owned(), entry("a file again"))]
        );
    }

    #[test]
    fn deleting_a_directory_and_recreating_part_of_it() {
        let server = InMemoryServer::in_memory();
        let first = commit_raw(
            &server,
            &[],
            vec![file("d/old", "old"), file("d/keep", "k")],
            "first",
        );
        let second = commit_raw(
            &server,
            &[first],
            vec![delete("d"), file("d/new", "new")],
            "second",
        );
        let paths: Vec<String> = listing(&server, &second)
            .into_iter()
            .map(|(p, _)| p)
            .collect();
        assert_eq!(
            paths,
            ["d/new"],
            "the delete applies first, then the creation"
        );
    }

    #[test]
    fn invalid_changes_are_rejected_with_the_offending_path() {
        let server = InMemoryServer::in_memory();
        let r = repo();
        let base = server
            .apply_changes(&r, None, &[file("f", "x"), file("d/g", "y")])
            .unwrap();

        // Deleting what is not there, at any depth.
        assert_eq!(
            err_of(server.apply_changes(&r, Some(base), &[delete("nope")])),
            ChangeError::MissingPath(path("nope"))
        );
        assert_eq!(
            err_of(server.apply_changes(&r, Some(base), &[delete("d/nope")])),
            ChangeError::MissingPath(path("d/nope"))
        );
        assert_eq!(
            err_of(server.apply_changes(&r, None, &[delete("anything")])),
            ChangeError::MissingPath(path("anything"))
        );

        // A file where a directory is needed.
        assert_eq!(
            err_of(server.apply_changes(&r, Some(base), &[file("f/inner", "z")])),
            ChangeError::NotADirectory(path("f"))
        );
        assert_eq!(
            err_of(server.apply_changes(&r, Some(base), &[delete("f/inner")])),
            ChangeError::NotADirectory(path("f"))
        );

        // Setting a path to a file while also changing things beneath it.
        assert_eq!(
            err_of(server.apply_changes(&r, None, &[file("x", "a"), file("x/y", "b")])),
            ChangeError::FileAndDirectory(path("x"))
        );

        // The same path twice.
        assert_eq!(
            err_of(server.apply_changes(&r, None, &[file("p", "1"), file("p", "2")])),
            ChangeError::DuplicatePath(path("p"))
        );
    }

    #[test]
    fn a_failed_application_changes_nothing() {
        let server = InMemoryServer::in_memory();
        let r = repo();
        let base = server.apply_changes(&r, None, &[file("f", "x")]).unwrap();
        let _ = server.apply_changes(&r, Some(base), &[file("g", "y"), delete("missing")]);
        // The base tree is unchanged, since trees are immutable.
        let files = server.files_in(&r, Some(base)).unwrap();
        assert_eq!(files.len(), 1);
    }

    #[test]
    fn the_same_files_give_the_same_tree_however_they_got_there() {
        let server = InMemoryServer::in_memory();
        // History A builds the end state in three steps, B in one.
        let a1 = commit_raw(&server, &[], vec![file("x", "1"), file("y/z", "2")], "a1");
        let a2 = commit_raw(
            &server,
            &[a1],
            vec![file("x", "changed"), file("w", "3")],
            "a2",
        );
        let a3 = commit_raw(&server, &[a2], vec![delete("y/z"), file("y/v", "4")], "a3");
        let b = commit_raw(
            &server,
            &[],
            vec![file("x", "changed"), file("w", "3"), file("y/v", "4")],
            "b",
        );
        assert_eq!(
            server.tree_at(&repo(), &a3).unwrap(),
            server.tree_at(&repo(), &b).unwrap()
        );
    }

    #[test]
    fn the_order_changes_are_listed_in_does_not_matter() {
        let server = InMemoryServer::in_memory();
        let r = repo();
        let changes = [
            file("b/y", "2"),
            file("a", "1"),
            file("b/x", "3"),
            file("c/d/e", "4"),
        ];
        let forward = server.apply_changes(&r, None, &changes).unwrap();
        let mut reversed = changes.to_vec();
        reversed.reverse();
        assert_eq!(server.apply_changes(&r, None, &reversed).unwrap(), forward);
    }

    #[test]
    fn an_empty_changeset_keeps_its_parents_tree() {
        let server = InMemoryServer::in_memory();
        let first = commit_raw(&server, &[], vec![file("f", "x")], "first");
        let same = commit_raw(&server, &[first], vec![], "no changes");
        assert_eq!(
            server.tree_at(&repo(), &first).unwrap(),
            server.tree_at(&repo(), &same).unwrap()
        );

        let empty = commit_raw(&server, &[], vec![], "empty root");
        assert_eq!(
            server.tree_at(&repo(), &empty).unwrap(),
            server.empty_tree(&repo()).unwrap()
        );
        assert!(listing(&server, &empty).is_empty());
    }

    #[test]
    fn only_the_first_parent_decides_the_tree() {
        let server = InMemoryServer::in_memory();
        let main = commit_raw(&server, &[], vec![file("main.txt", "m")], "main");
        let side = commit_raw(&server, &[], vec![file("side.txt", "s")], "side");
        // A merge changeset records changes relative to its first parent, so
        // the second parent's files appear only if the changeset adds them.
        let merge = commit_raw(
            &server,
            &[main, side],
            vec![file("merged.txt", "x")],
            "merge",
        );
        let paths: Vec<String> = listing(&server, &merge)
            .into_iter()
            .map(|(p, _)| p)
            .collect();
        assert_eq!(paths, ["main.txt", "merged.txt"]);
    }

    #[test]
    fn trees_are_cached_for_every_step_of_a_long_history() {
        let server = InMemoryServer::in_memory();
        let mut parents: Vec<ChangesetId> = Vec::new();
        let mut ids = Vec::new();
        for i in 0..300 {
            let id = commit_raw(
                &server,
                &parents,
                vec![file(&format!("dir{}/file{i}", i % 7), &format!("v{i}"))],
                &format!("link {i}"),
            );
            parents = vec![id];
            ids.push(id);
        }

        // One call walks the whole chain iteratively, without recursion.
        let tip = server.tree_at(&repo(), ids.last().unwrap()).unwrap();
        assert_eq!(server.files_in(&repo(), Some(tip)).unwrap().len(), 300);

        // Every intermediate tree is now cached.
        for id in &ids {
            assert!(server.cached_root(&repo(), id).unwrap().is_some());
        }
        // And asking again returns the same answer.
        assert_eq!(server.tree_at(&repo(), ids.last().unwrap()).unwrap(), tip);
        assert_eq!(server.files_at(&repo(), &ids[9]).unwrap().len(), 10);
    }

    #[test]
    fn unknown_changesets_are_reported() {
        let server = InMemoryServer::in_memory();
        let ghost = ChangesetId::from_bytes([9; 32]);
        assert!(matches!(
            server.tree_at(&repo(), &ghost),
            Err(ServerError::MissingChangeset(id)) if id == ghost
        ));
    }

    #[test]
    fn a_bad_changeset_in_history_fails_loudly() {
        let server = InMemoryServer::in_memory();
        // Appended behind the server's back, so nothing validated it.
        let bad = commit_raw(&server, &[], vec![delete("never existed")], "bad");
        assert!(matches!(
            server.tree_at(&repo(), &bad),
            Err(ServerError::InvalidChange(ChangeError::MissingPath(_)))
        ));
    }
}
