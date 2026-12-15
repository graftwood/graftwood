//! Reverting a changeset (task 3.16).
//!
//! A revert is a new changeset that undoes what an earlier one did, leaving
//! everything else alone. History is never rewritten: the bad change stays in
//! the log and a later change takes it back. That makes it the safe way to
//! undo a landing.
//!
//! It is a three-way merge arranged to subtract instead of add. The base is
//! the state right after the target changeset, ours is the state to revert
//! onto, and theirs is the state just before the target (the target's first
//! parent, or an empty tree for a root). Whatever the target changed, and
//! nobody changed since, goes back to how it was. A path that was changed
//! again after the target conflicts, since the server cannot know whether the
//! later change should survive.
//!
//! A merge changeset is reverted relative to its first parent, the line it
//! was merged into.

use graftwood_core::{ChangesetId, RepoId};
use graftwood_store::{BlobStore, MetaStore};

use crate::merge::{Conflict, TreeMerge};
use crate::{CreatedChangeset, NewChangeset, Server, ServerError};

/// What to revert, where, and how to record it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RevertRequest {
    /// The changeset whose effect is to be undone.
    pub target: ChangesetId,
    /// The changeset to build on, usually the current head of a ref. The
    /// revert becomes its child.
    pub onto: ChangesetId,
    pub author: String,
    pub message: String,
    pub timestamp_secs: i64,
}

/// What a revert did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RevertOutcome {
    /// The revert changeset, recorded.
    Reverted(CreatedChangeset),
    /// Nothing to undo: the state at `onto` already looks as it did before the
    /// target, in every path the target touched.
    NothingToRevert,
    /// Something the target changed was changed again since. Nothing was
    /// stored.
    Conflicts(Vec<Conflict>),
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// Undo the effect of `request.target` on top of `request.onto`.
    pub fn revert(
        &self,
        repo: &RepoId,
        request: RevertRequest,
    ) -> Result<RevertOutcome, ServerError> {
        let RevertRequest {
            target,
            onto,
            author,
            message,
            timestamp_secs,
        } = request;
        let changeset = self.changeset(repo, &target)?;
        self.generation_of(repo, &onto)?;

        let after_target = self.tree_at(repo, &target)?;
        let before_target = match changeset.first_parent() {
            Some(parent) => Some(self.tree_at(repo, parent)?),
            None => None,
        };
        let current = self.tree_at(repo, &onto)?;

        let reverted =
            match self.merge_trees(repo, Some(after_target), Some(current), before_target)? {
                TreeMerge::Clean(tree) => tree,
                TreeMerge::Conflicts(conflicts) => return Ok(RevertOutcome::Conflicts(conflicts)),
            };
        if reverted == current {
            return Ok(RevertOutcome::NothingToRevert);
        }

        let changes = self.changes_between(repo, Some(current), Some(reverted))?;
        let created = self.create_changeset(
            repo,
            NewChangeset {
                parents: vec![onto],
                changes,
                author,
                message,
                timestamp_secs,
            },
        )?;
        Ok(RevertOutcome::Reverted(created))
    }
}

#[cfg(test)]
mod tests {
    use graftwood_core::RefName;

    use super::*;
    use crate::InMemoryServer;
    use crate::LandOutcome;
    use crate::merge::ConflictKind;
    use crate::testutil::*;

    fn request(target: ChangesetId, onto: ChangesetId) -> RevertRequest {
        RevertRequest {
            target,
            onto,
            author: "reverter".into(),
            message: "revert".into(),
            timestamp_secs: 7,
        }
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    fn reverted(outcome: RevertOutcome) -> CreatedChangeset {
        match outcome {
            RevertOutcome::Reverted(created) => created,
            other => panic!("expected a revert, got {other:?}"),
        }
    }

    #[test]
    fn the_latest_change_is_undone() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("f", "1"), ("keep", "k")], &[], "base");
        let bad = make(
            &server,
            &[base],
            &[("f", "broken"), ("added", "oops")],
            &[],
            "bad change",
        );

        let created = reverted(server.revert(&repo(), request(bad, bad)).unwrap());
        assert_eq!(
            contents(&server, &created.id),
            pairs(&[("f", "1"), ("keep", "k")])
        );
        let stored = server
            .find_changeset(&repo(), &created.id)
            .unwrap()
            .unwrap();
        assert_eq!(stored.parents(), [bad]);
        assert_eq!(
            (stored.author(), stored.message(), stored.timestamp_secs()),
            ("reverter", "revert", 7)
        );
        // History is not rewritten: the bad change is still there.
        assert_eq!(
            contents(&server, &bad),
            pairs(&[("added", "oops"), ("f", "broken"), ("keep", "k")])
        );
    }

    #[test]
    fn an_earlier_change_can_be_undone_while_later_work_stays() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("a", "1"), ("b", "1")], &[], "base");
        let bad = make(&server, &[base], &[("a", "bad")], &[], "bad");
        let later = make(
            &server,
            &[bad],
            &[("b", "later work"), ("c", "new")],
            &[],
            "later",
        );

        let created = reverted(server.revert(&repo(), request(bad, later)).unwrap());
        assert_eq!(
            contents(&server, &created.id),
            pairs(&[("a", "1"), ("b", "later work"), ("c", "new")])
        );
    }

    #[test]
    fn a_deletion_is_undone_by_restoring_the_file() {
        let server = InMemoryServer::in_memory();
        let base = make(
            &server,
            &[],
            &[("a", "1"), ("gone", "precious")],
            &[],
            "base",
        );
        let oops = make(&server, &[base], &[], &["gone"], "deleted by mistake");
        let created = reverted(server.revert(&repo(), request(oops, oops)).unwrap());
        assert_eq!(
            contents(&server, &created.id),
            pairs(&[("a", "1"), ("gone", "precious")])
        );
    }

    #[test]
    fn reverting_a_root_changeset_removes_what_it_added() {
        let server = InMemoryServer::in_memory();
        let root = make(&server, &[], &[("a", "1"), ("d/b", "2")], &[], "root");
        let more = make(&server, &[root], &[("later", "x")], &[], "more");
        let created = reverted(server.revert(&repo(), request(root, more)).unwrap());
        assert_eq!(contents(&server, &created.id), pairs(&[("later", "x")]));
    }

    #[test]
    fn something_changed_again_since_conflicts() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("f", "1")], &[], "base");
        let bad = make(&server, &[base], &[("f", "bad")], &[], "bad");
        let after = make(&server, &[bad], &[("f", "edited again")], &[], "after");
        let RevertOutcome::Conflicts(conflicts) =
            server.revert(&repo(), request(bad, after)).unwrap()
        else {
            panic!("expected conflicts");
        };
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].path.as_str(), "f");
        assert_eq!(conflicts[0].kind(), ConflictKind::ModifyModify);
    }

    #[test]
    fn a_change_that_was_already_undone_has_nothing_to_revert() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("f", "1")], &[], "base");
        let bad = make(&server, &[base], &[("f", "bad")], &[], "bad");
        let undone = reverted(server.revert(&repo(), request(bad, bad)).unwrap());
        assert_eq!(
            server.revert(&repo(), request(bad, undone.id)).unwrap(),
            RevertOutcome::NothingToRevert
        );
    }

    #[test]
    fn reverting_twice_returns_the_same_changeset() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("f", "1")], &[], "base");
        let bad = make(&server, &[base], &[("f", "bad")], &[], "bad");
        let first = reverted(server.revert(&repo(), request(bad, bad)).unwrap());
        let again = reverted(server.revert(&repo(), request(bad, bad)).unwrap());
        assert!(first.is_new && !again.is_new);
        assert_eq!((first.id, first.seq), (again.id, again.seq));
    }

    #[test]
    fn a_revert_can_itself_be_reverted() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("f", "1")], &[], "base");
        let change = make(&server, &[base], &[("f", "2"), ("g", "new")], &[], "change");
        let undo = reverted(server.revert(&repo(), request(change, change)).unwrap());
        let redo = reverted(server.revert(&repo(), request(undo.id, undo.id)).unwrap());
        assert_eq!(contents(&server, &redo.id), contents(&server, &change));
    }

    #[test]
    fn a_merge_changeset_is_reverted_relative_to_its_first_parent() {
        let server = InMemoryServer::in_memory();
        let fork = make(&server, &[], &[("s", "s")], &[], "fork");
        let main = make(&server, &[fork], &[("m", "main work")], &[], "main");
        let feature = make(&server, &[fork], &[("f", "feature work")], &[], "feature");
        let merge = make(
            &server,
            &[main, feature],
            &[("f", "feature work")],
            &[],
            "merge feature",
        );

        // Undoing the merge removes what it brought into main.
        let created = reverted(server.revert(&repo(), request(merge, merge)).unwrap());
        assert_eq!(
            contents(&server, &created.id),
            pairs(&[("m", "main work"), ("s", "s")])
        );
    }

    #[test]
    fn a_revert_lands_like_any_other_change() {
        let server = InMemoryServer::in_memory();
        let main = RefName::new("main").unwrap();
        let base = make(&server, &[], &[("f", "1")], &[], "base");
        let bad = make(&server, &[base], &[("f", "bad")], &[], "bad");
        server.land(&repo(), &bad, &main).unwrap();

        let head = server.get_ref(&repo(), &main).unwrap().unwrap();
        let undo = reverted(server.revert(&repo(), request(bad, head)).unwrap());
        assert!(matches!(
            server.land(&repo(), &undo.id, &main).unwrap(),
            LandOutcome::Landed { rebased: 0, .. }
        ));
        let head = server.get_ref(&repo(), &main).unwrap().unwrap();
        assert_eq!(contents(&server, &head), pairs(&[("f", "1")]));
    }

    #[test]
    fn unknown_changesets_are_reported() {
        let server = InMemoryServer::in_memory();
        let a = make(&server, &[], &[("f", "1")], &[], "a");
        let ghost = ChangesetId::from_bytes([4; 32]);
        assert!(matches!(
            server.revert(&repo(), request(ghost, a)),
            Err(ServerError::MissingChangeset(_))
        ));
        assert!(matches!(
            server.revert(&repo(), request(a, ghost)),
            Err(ServerError::MissingChangeset(_))
        ));
    }
}
