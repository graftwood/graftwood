//! Three-way merging of trees (task 3.13, ADR 0017).
//!
//! Merging combines two trees, `ours` and `theirs`, that both grew from a
//! common `base`. Each name is decided on its own:
//!
//! - if both sides are the same, that is the result;
//! - if only one side differs from the base, that side's version wins;
//! - if both sides are directories, they are merged recursively (a directory
//!   that a side emptied counts as an empty directory, not as a deletion of
//!   everything in it);
//! - otherwise the two sides disagree and the name is a [`Conflict`].
//!
//! The unit of merging is the file. Two sides that change the same file in
//! different ways conflict, even if they changed different lines, because the
//! server does not interpret file contents. Subtrees that are identical on
//! the sides being compared are skipped without being read, so merging costs
//! in proportion to what changed.
//!
//! Conflicts are returned as data. The server never stores a conflicted
//! tree: a caller resolves the conflicts and creates a changeset with the
//! resolution.

use std::collections::BTreeSet;

use graftwood_core::{RepoId, RepoPath, Tree, TreeEntry, TreeId};
use graftwood_store::{BlobStore, MetaStore, TreeStore};

use crate::{Server, ServerError};

pub use graftwood_proto::{Conflict, ConflictKind, MergeEntry};

/// The result of merging two trees.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TreeMerge {
    /// The sides combined with no conflicts. This is the merged root, the
    /// empty tree if nothing is left.
    Clean(TreeId),
    /// The sides disagree. Every conflict is listed, sorted by path.
    Conflicts(Vec<Conflict>),
}

/// If each side is a directory or nothing, the two as directories (`None`
/// being the empty one), provided at least one is really there.
fn both_directories(
    ours: Option<TreeEntry>,
    theirs: Option<TreeEntry>,
) -> Option<(Option<TreeId>, Option<TreeId>)> {
    let dir = |entry: Option<TreeEntry>| match entry {
        Some(TreeEntry::Dir(id)) => Some(Some(id)),
        None => Some(None),
        Some(TreeEntry::File { .. }) => None,
    };
    match (dir(ours)?, dir(theirs)?) {
        (None, None) => None,
        pair => Some(pair),
    }
}

fn path_of(text: &str) -> RepoPath {
    RepoPath::new(text).expect("paths built from valid names are valid")
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// An absent tree and the empty tree are the same thing: `None`.
    fn normalize(&self, repo: &RepoId, id: Option<TreeId>) -> Result<Option<TreeId>, ServerError> {
        match id {
            Some(id) if self.load_tree(repo, &id)?.is_empty() => Ok(None),
            other => Ok(other),
        }
    }

    /// Merge `ours` and `theirs`, which both descend from `base` (`None` is
    /// the empty tree).
    pub fn merge_trees(
        &self,
        repo: &RepoId,
        base: Option<TreeId>,
        ours: Option<TreeId>,
        theirs: Option<TreeId>,
    ) -> Result<TreeMerge, ServerError> {
        let base = self.normalize(repo, base)?;
        let ours = self.normalize(repo, ours)?;
        let theirs = self.normalize(repo, theirs)?;

        let mut conflicts = Vec::new();
        let merged = self.merge_level(repo, base, ours, theirs, "", &mut conflicts)?;
        if conflicts.is_empty() {
            return Ok(TreeMerge::Clean(match merged {
                Some(root) => root,
                None => self.empty_tree(repo)?,
            }));
        }
        conflicts.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(TreeMerge::Conflicts(conflicts))
    }

    fn merge_level(
        &self,
        repo: &RepoId,
        base: Option<TreeId>,
        ours: Option<TreeId>,
        theirs: Option<TreeId>,
        prefix: &str,
        conflicts: &mut Vec<Conflict>,
    ) -> Result<Option<TreeId>, ServerError> {
        // Whole subtrees that agree need not be read.
        if ours == theirs || base == theirs {
            return Ok(ours);
        }
        if base == ours {
            return Ok(theirs);
        }

        let load = |id: Option<TreeId>| match id {
            Some(id) => self.load_tree(repo, &id),
            None => Ok(Tree::new()),
        };
        let (base_tree, our_tree, their_tree) = (load(base)?, load(ours)?, load(theirs)?);
        let names: BTreeSet<&str> = [&base_tree, &our_tree, &their_tree]
            .into_iter()
            .flat_map(|tree| tree.iter().map(|(name, _)| name.as_str()))
            .collect();

        let mut merged = Tree::new();
        for name in names {
            let path = format!("{prefix}{name}");
            let b = base_tree.get(name).copied();
            let o = our_tree.get(name).copied();
            let t = their_tree.get(name).copied();

            let result = if o == t || b == t {
                o
            } else if b == o {
                t
            } else if let Some((od, td)) = both_directories(o, t)
                && !matches!(b, Some(TreeEntry::File { .. }))
            {
                // A directory that a side emptied (so it has no entry any
                // more) is a directory with nothing in it: merge the files,
                // not the directory, or deleting the last file of a directory
                // would conflict with anyone adding another beside it.
                let base_dir = match b {
                    Some(TreeEntry::Dir(bd)) => Some(bd),
                    _ => None,
                };
                self.merge_level(repo, base_dir, od, td, &format!("{path}/"), conflicts)?
                    .map(TreeEntry::Dir)
            } else {
                conflicts.push(Conflict {
                    path: path_of(&path),
                    base: b.map(Into::into),
                    ours: o.map(Into::into),
                    theirs: t.map(Into::into),
                });
                continue;
            };

            if let Some(entry) = result {
                merged.insert(
                    graftwood_core::Name::new(name).expect("names come from valid trees"),
                    entry,
                );
            }
        }
        if merged.is_empty() {
            Ok(None)
        } else {
            Ok(Some(TreeStore::put_tree(self.meta(), repo, &merged)?))
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use graftwood_core::{Change, FileMode};
    use proptest::prelude::*;

    use super::*;
    use crate::InMemoryServer;
    use crate::testutil::*;

    /// A tree built from `(path, content)` pairs.
    fn tree(server: &InMemoryServer, files: &[(&str, &str)]) -> TreeId {
        let changes: Vec<Change> = files.iter().map(|(p, c)| file(p, c)).collect();
        server.apply_changes(&repo(), None, &changes).unwrap()
    }

    fn merge(server: &InMemoryServer, base: TreeId, ours: TreeId, theirs: TreeId) -> TreeMerge {
        server
            .merge_trees(&repo(), Some(base), Some(ours), Some(theirs))
            .unwrap()
    }

    fn paths(server: &InMemoryServer, id: TreeId) -> Vec<String> {
        server
            .files_in(&repo(), Some(id))
            .unwrap()
            .into_iter()
            .map(|(p, _)| p.to_string())
            .collect()
    }

    fn clean(result: TreeMerge) -> TreeId {
        match result {
            TreeMerge::Clean(id) => id,
            TreeMerge::Conflicts(c) => panic!("unexpected conflicts: {c:?}"),
        }
    }

    fn conflicts(result: TreeMerge) -> Vec<Conflict> {
        match result {
            TreeMerge::Conflicts(c) => c,
            TreeMerge::Clean(_) => panic!("expected conflicts"),
        }
    }

    fn conflict_paths(c: &[Conflict]) -> Vec<String> {
        c.iter().map(|c| c.path.to_string()).collect()
    }

    #[test]
    fn edits_to_different_files_combine() {
        let server = InMemoryServer::in_memory();
        let base = tree(&server, &[("a", "1"), ("b", "1"), ("c", "1")]);
        let ours = tree(&server, &[("a", "ours"), ("b", "1"), ("c", "1")]);
        let theirs = tree(&server, &[("a", "1"), ("b", "theirs"), ("c", "1")]);
        let merged = clean(merge(&server, base, ours, theirs));
        assert_eq!(
            merged,
            tree(&server, &[("a", "ours"), ("b", "theirs"), ("c", "1")])
        );
    }

    #[test]
    fn a_change_on_one_side_alone_wins() {
        let server = InMemoryServer::in_memory();
        let base = tree(&server, &[("f", "1")]);
        let changed = tree(&server, &[("f", "2")]);
        assert_eq!(clean(merge(&server, base, changed, base)), changed);
        assert_eq!(clean(merge(&server, base, base, changed)), changed);
    }

    #[test]
    fn the_same_change_on_both_sides_is_not_a_conflict() {
        let server = InMemoryServer::in_memory();
        let base = tree(&server, &[("f", "1"), ("g", "1")]);
        let both = tree(&server, &[("f", "2")]);
        // Both edited f identically, and both deleted g.
        assert_eq!(clean(merge(&server, base, both, both)), both);
    }

    #[test]
    fn deletions_merge_with_untouched_files() {
        let server = InMemoryServer::in_memory();
        let base = tree(&server, &[("keep", "k"), ("drop", "d"), ("edit", "1")]);
        let ours = tree(&server, &[("keep", "k"), ("edit", "1")]); // deleted drop
        let theirs = tree(&server, &[("keep", "k"), ("drop", "d"), ("edit", "2")]);
        let merged = clean(merge(&server, base, ours, theirs));
        assert_eq!(merged, tree(&server, &[("keep", "k"), ("edit", "2")]));
    }

    #[test]
    fn both_sides_changing_one_file_differently_conflicts() {
        let server = InMemoryServer::in_memory();
        let base = tree(&server, &[("f", "1")]);
        let ours = tree(&server, &[("f", "ours")]);
        let theirs = tree(&server, &[("f", "theirs")]);
        let c = conflicts(merge(&server, base, ours, theirs));
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].path, path("f"));
        assert_eq!(c[0].kind(), ConflictKind::ModifyModify);
        assert_eq!(c[0].base, Some(MergeEntry::File(entry("1"))));
        assert_eq!(c[0].ours, Some(MergeEntry::File(entry("ours"))));
        assert_eq!(c[0].theirs, Some(MergeEntry::File(entry("theirs"))));
    }

    #[test]
    fn deleting_on_one_side_and_editing_on_the_other_conflicts() {
        let server = InMemoryServer::in_memory();
        let base = tree(&server, &[("f", "1"), ("other", "o")]);
        let deleted = tree(&server, &[("other", "o")]);
        let edited = tree(&server, &[("f", "2"), ("other", "o")]);
        let c = conflicts(merge(&server, base, deleted, edited));
        assert_eq!(c[0].kind(), ConflictKind::DeleteModify);
        assert_eq!((c[0].ours, c[0].theirs.is_some()), (None, true));
        // And with the sides the other way round.
        let c = conflicts(merge(&server, base, edited, deleted));
        assert_eq!(c[0].kind(), ConflictKind::DeleteModify);
    }

    #[test]
    fn creating_the_same_path_differently_conflicts_and_identically_does_not() {
        let server = InMemoryServer::in_memory();
        let base = tree(&server, &[("keep", "k")]);
        let one = tree(&server, &[("keep", "k"), ("new", "A")]);
        let other = tree(&server, &[("keep", "k"), ("new", "B")]);
        let c = conflicts(merge(&server, base, one, other));
        assert_eq!(c[0].kind(), ConflictKind::AddAdd);
        assert_eq!(c[0].base, None);
        assert_eq!(clean(merge(&server, base, one, one)), one);
    }

    #[test]
    fn a_file_on_one_side_and_a_directory_on_the_other_conflicts() {
        let server = InMemoryServer::in_memory();
        let base = tree(&server, &[("x", "was a file")]);
        let file_side = tree(&server, &[("x", "edited file")]);
        let dir_side = tree(&server, &[("x/inner", "now a directory")]);
        let c = conflicts(merge(&server, base, file_side, dir_side));
        assert_eq!(c[0].path, path("x"));
        assert_eq!(c[0].kind(), ConflictKind::FileDirectory);
    }

    #[test]
    fn emptying_a_directory_does_not_conflict_with_adding_beside_its_files() {
        let server = InMemoryServer::in_memory();
        let base = tree(&server, &[("docs/readme.md", "r"), ("a.txt", "a")]);
        // One side deletes the only file in docs/, so docs/ is gone.
        let emptied = tree(&server, &[("a.txt", "a")]);
        // The other adds a file next to it.
        let added = tree(
            &server,
            &[
                ("docs/readme.md", "r"),
                ("docs/new.md", "n"),
                ("a.txt", "a"),
            ],
        );
        for (ours, theirs) in [(emptied, added), (added, emptied)] {
            let merged = clean(merge(&server, base, ours, theirs));
            assert_eq!(paths(&server, merged), ["a.txt", "docs/new.md"]);
        }
    }

    #[test]
    fn emptying_a_directory_still_conflicts_with_editing_the_file_it_removed() {
        let server = InMemoryServer::in_memory();
        let base = tree(&server, &[("docs/readme.md", "r")]);
        let emptied = server.empty_tree(&repo()).unwrap();
        let edited = tree(&server, &[("docs/readme.md", "changed")]);
        let c = conflicts(merge(&server, base, emptied, edited));
        assert_eq!(conflict_paths(&c), ["docs/readme.md"]);
    }

    #[test]
    fn a_directory_emptied_on_both_sides_stays_gone() {
        let server = InMemoryServer::in_memory();
        let base = tree(&server, &[("docs/readme.md", "r"), ("a.txt", "a")]);
        let gone = tree(&server, &[("a.txt", "a")]);
        let merged = clean(merge(&server, base, gone, gone));
        assert_eq!(paths(&server, merged), ["a.txt"]);
    }

    #[test]
    fn directories_merge_recursively() {
        let server = InMemoryServer::in_memory();
        let base = tree(&server, &[("src/a.rs", "a"), ("src/lib/mod.rs", "m")]);
        let ours = tree(
            &server,
            &[
                ("src/a.rs", "a"),
                ("src/lib/mod.rs", "m"),
                ("src/ours.rs", "o"),
            ],
        );
        let theirs = tree(
            &server,
            &[
                ("src/a.rs", "a"),
                ("src/lib/mod.rs", "m2"),
                ("docs/new.md", "d"),
            ],
        );
        let merged = clean(merge(&server, base, ours, theirs));
        assert_eq!(
            paths(&server, merged),
            ["docs/new.md", "src/a.rs", "src/lib/mod.rs", "src/ours.rs"]
        );
        assert_eq!(
            merged,
            tree(
                &server,
                &[
                    ("src/a.rs", "a"),
                    ("src/lib/mod.rs", "m2"),
                    ("src/ours.rs", "o"),
                    ("docs/new.md", "d")
                ]
            )
        );
    }

    #[test]
    fn deleting_a_directory_conflicts_with_editing_a_file_in_it() {
        let server = InMemoryServer::in_memory();
        let base = tree(&server, &[("d/x", "1"), ("d/y", "2"), ("keep", "k")]);
        let gone = tree(&server, &[("keep", "k")]);
        let touched = tree(&server, &[("d/x", "edited"), ("d/y", "2"), ("keep", "k")]);
        // Trees cannot tell "deleted the directory" from "deleted every file
        // in it", so the conflict is the file that was edited (ADR 0059).
        let c = conflicts(merge(&server, base, gone, touched));
        assert_eq!(conflict_paths(&c), ["d/x"], "reported at the file");
        assert_eq!(c[0].kind(), ConflictKind::DeleteModify);

        // Deleting a directory the other side left alone is fine.
        let untouched = base;
        assert_eq!(clean(merge(&server, base, gone, untouched)), gone);
    }

    #[test]
    fn every_conflict_is_reported_sorted_by_path() {
        let server = InMemoryServer::in_memory();
        let base = tree(
            &server,
            &[("z", "1"), ("m/n", "1"), ("a", "1"), ("fine", "1")],
        );
        let ours = tree(
            &server,
            &[("z", "o"), ("m/n", "o"), ("a", "o"), ("fine", "o")],
        );
        let theirs = tree(
            &server,
            &[("z", "t"), ("m/n", "t"), ("a", "t"), ("fine", "1")],
        );
        let c = conflicts(merge(&server, base, ours, theirs));
        assert_eq!(conflict_paths(&c), ["a", "m/n", "z"]);
    }

    #[test]
    fn a_mode_change_and_a_content_change_to_one_file_conflict() {
        let server = InMemoryServer::in_memory();
        let make = |content: &str, mode| {
            server
                .apply_changes(&repo(), None, &[file_with_mode("run", content, mode)])
                .unwrap()
        };
        let base = make("v1", FileMode::Regular);
        let ours = make("v1", FileMode::Executable);
        let theirs = make("v2", FileMode::Regular);
        // The file is the unit of merging, so these are two changes to one file.
        assert_eq!(
            conflicts(merge(&server, base, ours, theirs))[0].kind(),
            ConflictKind::ModifyModify
        );
    }

    #[test]
    fn histories_with_no_common_base_merge_from_the_empty_tree() {
        let server = InMemoryServer::in_memory();
        let ours = tree(&server, &[("a", "1"), ("shared", "same")]);
        let theirs = tree(&server, &[("b", "2"), ("shared", "same")]);
        let merged = clean(
            server
                .merge_trees(&repo(), None, Some(ours), Some(theirs))
                .unwrap(),
        );
        assert_eq!(paths(&server, merged), ["a", "b", "shared"]);

        let theirs_clash = tree(&server, &[("a", "different")]);
        let c = conflicts(
            server
                .merge_trees(&repo(), None, Some(ours), Some(theirs_clash))
                .unwrap(),
        );
        assert_eq!(c[0].kind(), ConflictKind::AddAdd);
    }

    #[test]
    fn the_empty_tree_and_no_tree_are_the_same() {
        let server = InMemoryServer::in_memory();
        let empty = server.empty_tree(&repo()).unwrap();
        let t = tree(&server, &[("f", "1")]);
        let merged = server
            .merge_trees(&repo(), Some(empty), Some(t), None)
            .unwrap();
        assert_eq!(clean(merged), t);
        assert_eq!(
            clean(
                server
                    .merge_trees(&repo(), None, Some(empty), None)
                    .unwrap()
            ),
            empty
        );
    }

    #[test]
    fn merging_leaves_the_inputs_untouched() {
        let server = InMemoryServer::in_memory();
        let base = tree(&server, &[("f", "1")]);
        let ours = tree(&server, &[("f", "o")]);
        let theirs = tree(&server, &[("f", "t")]);
        let _ = merge(&server, base, ours, theirs);
        assert_eq!(paths(&server, ours), ["f"]);
        assert_eq!(
            server.files_in(&repo(), Some(ours)).unwrap()[0].1,
            entry("o")
        );
    }

    // ---- properties over random trees ----

    type Files = BTreeMap<String, u8>;

    fn files() -> impl Strategy<Value = Files> {
        let component = prop_oneof![Just("a"), Just("b"), Just("c")];
        let path = proptest::collection::vec(component, 1..4).prop_map(|p| p.join("/"));
        proptest::collection::btree_map(path, 0u8..3, 0..10).prop_map(|map| {
            let keys: Vec<String> = map.keys().cloned().collect();
            map.into_iter()
                .filter(|(p, _)| {
                    !keys
                        .iter()
                        .any(|q| q != p && p.starts_with(&format!("{q}/")))
                })
                .collect()
        })
    }

    fn build(server: &InMemoryServer, files: &Files) -> TreeId {
        let changes: Vec<Change> = files
            .iter()
            .map(|(p, v)| file(p, &format!("v{v}")))
            .collect();
        server.apply_changes(&repo(), None, &changes).unwrap()
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(128))]

        #[test]
        fn merging_with_oneself_or_the_base_is_the_identity(
            base in files(), side in files(),
        ) {
            let server = InMemoryServer::in_memory();
            let (b, s) = (build(&server, &base), build(&server, &side));
            prop_assert_eq!(merge(&server, b, s, s), TreeMerge::Clean(s));
            prop_assert_eq!(merge(&server, b, s, b), TreeMerge::Clean(s));
            prop_assert_eq!(merge(&server, b, b, s), TreeMerge::Clean(s));
        }

        #[test]
        fn swapping_the_sides_gives_the_same_result(
            base in files(), x in files(), y in files(),
        ) {
            let server = InMemoryServer::in_memory();
            let (b, xt, yt) = (build(&server, &base), build(&server, &x), build(&server, &y));
            match (merge(&server, b, xt, yt), merge(&server, b, yt, xt)) {
                (TreeMerge::Clean(a), TreeMerge::Clean(c)) => prop_assert_eq!(a, c),
                (TreeMerge::Conflicts(a), TreeMerge::Conflicts(c)) => {
                    let swap = |list: &[Conflict]| -> Vec<(RepoPath, Option<MergeEntry>, Option<MergeEntry>)> {
                        list.iter().map(|k| (k.path.clone(), k.ours, k.theirs)).collect()
                    };
                    let swapped: Vec<_> = swap(&c).into_iter().map(|(p, o, t)| (p, t, o)).collect();
                    prop_assert_eq!(swap(&a), swapped);
                }
                (a, c) => prop_assert!(false, "one clean, one conflicted: {a:?} / {c:?}"),
            }
        }

        #[test]
        fn disjoint_edits_always_combine(
            base in files(),
            ours_edit in proptest::collection::btree_map(
                prop_oneof![Just("a/p"), Just("a/q"), Just("b")].prop_map(String::from), 0u8..3, 0..3),
            theirs_edit in proptest::collection::btree_map(
                prop_oneof![Just("c/r"), Just("c/s"), Just("d")].prop_map(String::from), 0u8..3, 0..3),
        ) {
            // `ours` only touches a/ and b, `theirs` only c/ and d, and the base
            // lives under z/, so the three cannot clash.
            let base: Files = base.into_iter().map(|(p, v)| (format!("z/{p}"), v)).collect();
            let server = InMemoryServer::in_memory();
            let mut o = base.clone(); o.extend(ours_edit.clone());
            let mut t = base.clone(); t.extend(theirs_edit.clone());
            let mut both = base.clone(); both.extend(ours_edit); both.extend(theirs_edit);
            let (b, ot, tt) = (build(&server, &base), build(&server, &o), build(&server, &t));
            prop_assert_eq!(merge(&server, b, ot, tt), TreeMerge::Clean(build(&server, &both)));
        }
    }
}
