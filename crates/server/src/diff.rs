//! Comparing trees and changesets (task 3.10).
//!
//! Differences are reported per file, with the blob IDs on each side. They say
//! which files changed and how, not what changed inside them. Comparing two
//! trees skips every subtree whose ID is the same on both sides without
//! reading it, so the cost depends on how much changed, not on how big the
//! repository is.
//!
//! [`Server::changes_between`] is the same walk expressed as the change list
//! that turns one tree into the other. Merge, rebase and revert use it to
//! record their result as a changeset. Its output follows the application
//! rules of ADR 0015, so applying it to the old tree gives exactly the new
//! one.

use std::collections::BTreeSet;

use graftwood_core::{Change, ChangesetId, RepoId, RepoPath, TreeEntry, TreeId};
use graftwood_store::{BlobStore, MetaStore};

use crate::tree_ops::FileEntry;
use crate::{Server, ServerError};

/// One file that differs between two trees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DiffEntry {
    Added {
        path: RepoPath,
        new: FileEntry,
    },
    Removed {
        path: RepoPath,
        old: FileEntry,
    },
    /// The content or the mode changed.
    Modified {
        path: RepoPath,
        old: FileEntry,
        new: FileEntry,
    },
}

impl DiffEntry {
    pub fn path(&self) -> &RepoPath {
        match self {
            Self::Added { path, .. } | Self::Removed { path, .. } | Self::Modified { path, .. } => {
                path
            }
        }
    }
}

/// A changeset's differences from the best common ancestor it shares with
/// another changeset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeBaseDiff {
    /// The common ancestor compared against, or `None` if the histories are
    /// unrelated and the comparison is against an empty tree.
    pub base: Option<ChangesetId>,
    pub entries: Vec<DiffEntry>,
}

fn path_of(text: &str) -> RepoPath {
    RepoPath::new(text).expect("paths built from valid names are valid")
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// The tree at `id`, or the empty tree (`None`) when there is no `id`.
    fn load_or_empty(
        &self,
        repo: &RepoId,
        id: Option<TreeId>,
    ) -> Result<graftwood_core::Tree, ServerError> {
        match id {
            Some(id) => self.load_tree(repo, &id),
            None => Ok(graftwood_core::Tree::new()),
        }
    }

    /// The files that differ between two trees (`None` is the empty tree),
    /// sorted by path.
    pub fn diff_trees(
        &self,
        repo: &RepoId,
        old: Option<TreeId>,
        new: Option<TreeId>,
    ) -> Result<Vec<DiffEntry>, ServerError> {
        let mut out = Vec::new();
        self.diff_level(repo, old, new, "", &mut out)?;
        out.sort_by(|a, b| a.path().cmp(b.path()));
        Ok(out)
    }

    fn diff_level(
        &self,
        repo: &RepoId,
        old: Option<TreeId>,
        new: Option<TreeId>,
        prefix: &str,
        out: &mut Vec<DiffEntry>,
    ) -> Result<(), ServerError> {
        if old == new {
            return Ok(());
        }
        let (old_tree, new_tree) = (
            self.load_or_empty(repo, old)?,
            self.load_or_empty(repo, new)?,
        );
        let names: BTreeSet<&str> = old_tree
            .iter()
            .chain(new_tree.iter())
            .map(|(name, _)| name.as_str())
            .collect();

        for name in names {
            let path = format!("{prefix}{name}");
            let pair = (old_tree.get(name).copied(), new_tree.get(name).copied());
            match pair {
                (Some(a), Some(b)) if a == b => {}
                (Some(TreeEntry::Dir(a)), Some(TreeEntry::Dir(b))) => {
                    self.diff_level(repo, Some(a), Some(b), &format!("{path}/"), out)?;
                }
                (
                    Some(TreeEntry::File { blob: ob, mode: om }),
                    Some(TreeEntry::File { blob: nb, mode: nm }),
                ) => {
                    out.push(DiffEntry::Modified {
                        path: path_of(&path),
                        old: FileEntry { blob: ob, mode: om },
                        new: FileEntry { blob: nb, mode: nm },
                    });
                }
                (old_entry, new_entry) => {
                    // Present on one side only, or a file replaced by a
                    // directory or the reverse: everything on the old side is
                    // removed and everything on the new side is added.
                    if let Some(entry) = old_entry {
                        for (p, f) in self.entry_files(repo, &entry, &path)? {
                            out.push(DiffEntry::Removed { path: p, old: f });
                        }
                    }
                    if let Some(entry) = new_entry {
                        for (p, f) in self.entry_files(repo, &entry, &path)? {
                            out.push(DiffEntry::Added { path: p, new: f });
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// The files an entry stands for: itself, or everything under a directory.
    fn entry_files(
        &self,
        repo: &RepoId,
        entry: &TreeEntry,
        path: &str,
    ) -> Result<Vec<(RepoPath, FileEntry)>, ServerError> {
        match entry {
            TreeEntry::File { blob, mode } => Ok(vec![(
                path_of(path),
                FileEntry {
                    blob: *blob,
                    mode: *mode,
                },
            )]),
            TreeEntry::Dir(tree) => {
                let mut files = Vec::new();
                self.collect_files(repo, tree, &format!("{path}/"), &mut files)?;
                Ok(files)
            }
        }
    }

    /// The files that differ between the states after two changesets.
    pub fn diff_changesets(
        &self,
        repo: &RepoId,
        from: &ChangesetId,
        to: &ChangesetId,
    ) -> Result<Vec<DiffEntry>, ServerError> {
        let (old, new) = (self.tree_at(repo, from)?, self.tree_at(repo, to)?);
        self.diff_trees(repo, Some(old), Some(new))
    }

    /// What `tip` changes relative to the point where its history and
    /// `target`'s diverged: the changes a reviewer would be asked to approve
    /// before landing `tip` on `target`. Work that landed on `target` since
    /// the fork does not appear.
    ///
    /// Fails with [`ServerError::MultipleMergeBases`] when the histories have
    /// merged each other and there is no single point to compare against.
    pub fn diff_against_merge_base(
        &self,
        repo: &RepoId,
        target: &ChangesetId,
        tip: &ChangesetId,
    ) -> Result<MergeBaseDiff, ServerError> {
        let bases = self.merge_bases(repo, target, tip)?;
        let base = match bases.as_slice() {
            [] => None,
            [only] => Some(*only),
            _ => return Err(ServerError::MultipleMergeBases(bases)),
        };
        let old = match &base {
            Some(id) => Some(self.tree_at(repo, id)?),
            None => None,
        };
        let new = self.tree_at(repo, tip)?;
        Ok(MergeBaseDiff {
            base,
            entries: self.diff_trees(repo, old, Some(new))?,
        })
    }

    /// The changes that turn tree `old` into tree `new` when applied to it
    /// (`None` is the empty tree), in path order.
    ///
    /// A directory that disappears is one delete, a directory replaced by a
    /// file is one upsert, and a file replaced by a directory is a delete
    /// followed by upserts beneath it, as ADR 0015 prescribes.
    pub fn changes_between(
        &self,
        repo: &RepoId,
        old: Option<TreeId>,
        new: Option<TreeId>,
    ) -> Result<Vec<Change>, ServerError> {
        let mut out = Vec::new();
        self.changes_level(repo, old, new, "", &mut out)?;
        out.sort_by(|a, b| a.path().cmp(b.path()));
        Ok(out)
    }

    fn changes_level(
        &self,
        repo: &RepoId,
        old: Option<TreeId>,
        new: Option<TreeId>,
        prefix: &str,
        out: &mut Vec<Change>,
    ) -> Result<(), ServerError> {
        if old == new {
            return Ok(());
        }
        let (old_tree, new_tree) = (
            self.load_or_empty(repo, old)?,
            self.load_or_empty(repo, new)?,
        );
        let names: BTreeSet<&str> = old_tree
            .iter()
            .chain(new_tree.iter())
            .map(|(name, _)| name.as_str())
            .collect();

        let upsert = |path: &str, file: FileEntry| Change::Upsert {
            path: path_of(path),
            blob: file.blob,
            mode: file.mode,
        };
        for name in names {
            let path = format!("{prefix}{name}");
            let pair = (old_tree.get(name).copied(), new_tree.get(name).copied());
            match pair {
                (Some(a), Some(b)) if a == b => {}
                (Some(TreeEntry::Dir(a)), Some(TreeEntry::Dir(b))) => {
                    self.changes_level(repo, Some(a), Some(b), &format!("{path}/"), out)?;
                }
                // A file replaced by a file, or a directory replaced by a file,
                // is a single upsert.
                (Some(_), Some(TreeEntry::File { blob, mode })) => {
                    out.push(upsert(&path, FileEntry { blob, mode }));
                }
                (None, Some(TreeEntry::File { blob, mode })) => {
                    out.push(upsert(&path, FileEntry { blob, mode }));
                }
                // Anything that vanishes is a single delete.
                (Some(_), None) => out.push(Change::Delete {
                    path: path_of(&path),
                }),
                // A new directory, or a file replaced by a directory.
                (old_entry, Some(TreeEntry::Dir(tree))) => {
                    if old_entry.is_some() {
                        out.push(Change::Delete {
                            path: path_of(&path),
                        });
                    }
                    let mut files = Vec::new();
                    self.collect_files(repo, &tree, &format!("{path}/"), &mut files)?;
                    out.extend(files.into_iter().map(|(p, f)| upsert(p.as_str(), f)));
                }
                (None, None) => unreachable!("a name comes from one of the two trees"),
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use graftwood_core::FileMode;
    use proptest::prelude::*;

    use super::*;
    use crate::InMemoryServer;
    use crate::testutil::*;

    fn summary(entries: &[DiffEntry]) -> Vec<String> {
        entries
            .iter()
            .map(|e| match e {
                DiffEntry::Added { path, .. } => format!("+ {path}"),
                DiffEntry::Removed { path, .. } => format!("- {path}"),
                DiffEntry::Modified { path, .. } => format!("~ {path}"),
            })
            .collect()
    }

    fn diff(server: &InMemoryServer, a: &ChangesetId, b: &ChangesetId) -> Vec<String> {
        summary(&server.diff_changesets(&repo(), a, b).unwrap())
    }

    #[test]
    fn identical_changesets_have_no_differences() {
        let server = InMemoryServer::in_memory();
        let a = commit_raw(&server, &[], vec![file("f", "x")], "a");
        let same = commit_raw(&server, &[a], vec![], "same");
        assert!(diff(&server, &a, &same).is_empty());
        assert!(diff(&server, &a, &a).is_empty());
    }

    #[test]
    fn additions_removals_and_modifications_are_reported_in_path_order() {
        let server = InMemoryServer::in_memory();
        let a = commit_raw(
            &server,
            &[],
            vec![
                file("keep", "k"),
                file("change", "1"),
                file("gone", "g"),
                file("d/inner", "i"),
            ],
            "a",
        );
        let b = commit_raw(
            &server,
            &[a],
            vec![
                file("change", "2"),
                delete("gone"),
                file("new", "n"),
                file("d/inner", "i2"),
            ],
            "b",
        );
        assert_eq!(
            diff(&server, &a, &b),
            ["~ change", "~ d/inner", "- gone", "+ new"]
        );
        // And in the other direction the roles swap.
        assert_eq!(
            diff(&server, &b, &a),
            ["~ change", "~ d/inner", "+ gone", "- new"]
        );
    }

    #[test]
    fn entries_carry_the_blobs_on_each_side() {
        let server = InMemoryServer::in_memory();
        let a = commit_raw(&server, &[], vec![file("f", "old")], "a");
        let b = commit_raw(&server, &[a], vec![file("f", "new")], "b");
        let entries = server.diff_changesets(&repo(), &a, &b).unwrap();
        assert_eq!(
            entries,
            [DiffEntry::Modified {
                path: path("f"),
                old: entry("old"),
                new: entry("new")
            }]
        );
    }

    #[test]
    fn a_mode_change_alone_is_a_modification() {
        let server = InMemoryServer::in_memory();
        let a = commit_raw(&server, &[], vec![file("run", "#!")], "a");
        let b = commit_raw(
            &server,
            &[a],
            vec![file_with_mode("run", "#!", FileMode::Executable)],
            "b",
        );
        assert_eq!(diff(&server, &a, &b), ["~ run"]);
    }

    #[test]
    fn whole_directories_expand_to_their_files() {
        let server = InMemoryServer::in_memory();
        let a = commit_raw(
            &server,
            &[],
            vec![file("old/x", "x"), file("old/sub/y", "y")],
            "a",
        );
        let b = commit_raw(
            &server,
            &[a],
            vec![delete("old"), file("fresh/p", "p"), file("fresh/q/r", "r")],
            "b",
        );
        assert_eq!(
            diff(&server, &a, &b),
            ["+ fresh/p", "+ fresh/q/r", "- old/sub/y", "- old/x"]
        );
    }

    #[test]
    fn a_file_replaced_by_a_directory_and_back() {
        let server = InMemoryServer::in_memory();
        let a = commit_raw(&server, &[], vec![file("n", "file")], "a");
        let b = commit_raw(&server, &[a], vec![delete("n"), file("n/inner", "in")], "b");
        assert_eq!(diff(&server, &a, &b), ["- n", "+ n/inner"]);
        assert_eq!(diff(&server, &b, &a), ["+ n", "- n/inner"]);
    }

    #[test]
    fn a_small_change_in_a_large_tree_is_found_without_listing_the_rest() {
        let server = InMemoryServer::in_memory();
        let mut files = Vec::new();
        for d in 0..40 {
            for f in 0..25 {
                files.push(file(&format!("dir{d:02}/file{f:02}"), &format!("{d}-{f}")));
            }
        }
        let a = commit_raw(&server, &[], files, "big");
        let b = commit_raw(&server, &[a], vec![file("dir17/file03", "edited")], "edit");
        assert_eq!(diff(&server, &a, &b), ["~ dir17/file03"]);
    }

    #[test]
    fn diffs_can_start_from_nothing() {
        let server = InMemoryServer::in_memory();
        let a = commit_raw(&server, &[], vec![file("a", "1"), file("b/c", "2")], "a");
        let root = server.tree_at(&repo(), &a).unwrap();
        let entries = server.diff_trees(&repo(), None, Some(root)).unwrap();
        assert_eq!(summary(&entries), ["+ a", "+ b/c"]);
        assert!(server.diff_trees(&repo(), None, None).unwrap().is_empty());
        let removed = server.diff_trees(&repo(), Some(root), None).unwrap();
        assert_eq!(summary(&removed), ["- a", "- b/c"]);
    }

    #[test]
    fn against_the_merge_base_only_the_branchs_own_changes_show() {
        let server = InMemoryServer::in_memory();
        let fork = commit_raw(&server, &[], vec![file("shared", "s")], "fork");
        // main moves on after the fork, and the branch makes its own change.
        let main = commit_raw(&server, &[fork], vec![file("landed-on-main", "m")], "main");
        let branch = commit_raw(&server, &[fork], vec![file("branch-work", "b")], "branch");

        // A plain diff mixes in what main did.
        assert_eq!(
            diff(&server, &main, &branch),
            ["+ branch-work", "- landed-on-main"]
        );

        let against = server
            .diff_against_merge_base(&repo(), &main, &branch)
            .unwrap();
        assert_eq!(against.base, Some(fork));
        assert_eq!(summary(&against.entries), ["+ branch-work"]);
    }

    #[test]
    fn against_the_merge_base_of_unrelated_histories_everything_is_new() {
        let server = InMemoryServer::in_memory();
        let a = commit_raw(&server, &[], vec![file("a", "1")], "a");
        let b = commit_raw(&server, &[], vec![file("b", "2")], "b");
        let against = server.diff_against_merge_base(&repo(), &a, &b).unwrap();
        assert_eq!(against.base, None);
        assert_eq!(summary(&against.entries), ["+ b"]);
    }

    #[test]
    fn criss_cross_histories_have_no_single_base_to_compare_against() {
        let server = InMemoryServer::in_memory();
        let root = commit_raw(&server, &[], vec![file("r", "r")], "root");
        let a1 = commit_raw(&server, &[root], vec![file("a", "a")], "a1");
        let b1 = commit_raw(&server, &[root], vec![file("b", "b")], "b1");
        let m1 = commit_raw(&server, &[a1, b1], vec![file("b", "b")], "m1");
        let m2 = commit_raw(&server, &[b1, a1], vec![file("a", "a")], "m2");
        assert!(matches!(
            server.diff_against_merge_base(&repo(), &m1, &m2),
            Err(ServerError::MultipleMergeBases(bases)) if bases.len() == 2
        ));
    }

    #[test]
    fn changes_between_describes_each_kind_of_difference() {
        let server = InMemoryServer::in_memory();
        let a = commit_raw(
            &server,
            &[],
            vec![
                file("same", "s"),
                file("edit", "1"),
                file("gone", "g"),
                file("dir/x", "x"),
                file("was-file", "f"),
                file("was-dir/inner", "i"),
            ],
            "a",
        );
        let b = commit_raw(
            &server,
            &[a],
            vec![
                file("edit", "2"),
                delete("gone"),
                delete("dir"),
                delete("was-file"),
                file("was-file/now", "n"),
                file("was-dir", "now a file"),
                file("fresh/deep/z", "z"),
            ],
            "b",
        );
        let (old, new) = (
            Some(server.tree_at(&repo(), &a).unwrap()),
            Some(server.tree_at(&repo(), &b).unwrap()),
        );
        let changes = server.changes_between(&repo(), old, new).unwrap();
        let described: Vec<String> = changes
            .iter()
            .map(|c| match c {
                Change::Upsert { path, .. } => format!("upsert {path}"),
                Change::Delete { path } => format!("delete {path}"),
            })
            .collect();
        assert_eq!(
            described,
            [
                "delete dir",
                "upsert edit",
                "upsert fresh/deep/z",
                "delete gone",
                "upsert was-dir",
                "delete was-file",
                "upsert was-file/now",
            ]
        );
        // Applying them gives exactly the new tree.
        assert_eq!(
            server.apply_changes(&repo(), old, &changes).unwrap(),
            new.unwrap()
        );
    }

    // ---- properties over random trees ----

    /// A random set of files with no path nested under another file's path.
    fn file_set() -> impl Strategy<Value = BTreeMap<String, (u8, bool)>> {
        let component = prop_oneof![Just("a"), Just("b"), Just("c"), Just("d")];
        let path = proptest::collection::vec(component, 1..4).prop_map(|parts| parts.join("/"));
        proptest::collection::btree_map(path, (0u8..4, any::<bool>()), 0..14).prop_map(|map| {
            let paths: Vec<String> = map.keys().cloned().collect();
            map.into_iter()
                .filter(|(p, _)| {
                    !paths
                        .iter()
                        .any(|q| q != p && p.starts_with(&format!("{q}/")))
                })
                .collect()
        })
    }

    fn build(server: &InMemoryServer, files: &BTreeMap<String, (u8, bool)>) -> TreeId {
        let changes: Vec<Change> = files
            .iter()
            .map(|(p, (content, exec))| {
                file_with_mode(
                    p,
                    &format!("content {content}"),
                    if *exec {
                        FileMode::Executable
                    } else {
                        FileMode::Regular
                    },
                )
            })
            .collect();
        server.apply_changes(&repo(), None, &changes).unwrap()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(96))]

        #[test]
        fn applying_the_changes_between_two_trees_gives_the_second(
            old in file_set(),
            new in file_set(),
        ) {
            let server = InMemoryServer::in_memory();
            let (a, b) = (build(&server, &old), build(&server, &new));
            let changes = server.changes_between(&repo(), Some(a), Some(b)).unwrap();
            prop_assert_eq!(server.apply_changes(&repo(), Some(a), &changes).unwrap(), b);
            // And nothing is listed when nothing differs.
            prop_assert_eq!(changes.is_empty(), a == b);
        }

        #[test]
        fn the_diff_matches_the_difference_of_the_file_sets(
            old in file_set(),
            new in file_set(),
        ) {
            let server = InMemoryServer::in_memory();
            let (a, b) = (build(&server, &old), build(&server, &new));
            let entries = server.diff_trees(&repo(), Some(a), Some(b)).unwrap();

            let mut expected = BTreeMap::new();
            for (p, v) in &old {
                match new.get(p) {
                    None => { expected.insert(p.clone(), '-'); }
                    Some(nv) if nv != v => { expected.insert(p.clone(), '~'); }
                    Some(_) => {}
                }
            }
            for p in new.keys() {
                if !old.contains_key(p) { expected.insert(p.clone(), '+'); }
            }
            let got: BTreeMap<String, char> = entries
                .iter()
                .map(|e| (e.path().to_string(), match e {
                    DiffEntry::Added { .. } => '+',
                    DiffEntry::Removed { .. } => '-',
                    DiffEntry::Modified { .. } => '~',
                }))
                .collect();
            prop_assert_eq!(got, expected);
        }
    }
}
