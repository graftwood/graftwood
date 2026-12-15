//! Merging two changesets on the server (task 3.14).
//!
//! A merge is a changeset with two parents. Its changes are relative to the
//! first parent (`ours`) and are exactly what is needed to bring in what
//! `theirs` did, so the merged tree is `ours` plus those changes. The server
//! does the whole job: finds the common base, merges the trees (ADR 0017),
//! and records the result. Nothing is stored if there are conflicts.
//!
//! A merge is deterministic in its request, so repeating it returns the same
//! changeset (ADR 0016). The author, message and timestamp come from the
//! caller.

use graftwood_core::{ChangesetId, RepoId};
use graftwood_store::{BlobStore, MetaStore};

use crate::merge::{Conflict, TreeMerge};
use crate::{CreatedChangeset, NewChangeset, Server, ServerError};

/// What to merge, and how to record it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MergeRequest {
    /// The side the merge is made on. It becomes the first parent.
    pub ours: ChangesetId,
    /// The side being brought in. It becomes the second parent.
    pub theirs: ChangesetId,
    pub author: String,
    pub message: String,
    pub timestamp_secs: i64,
}

/// What a merge did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MergeOutcome {
    /// Everything in `theirs` is already in `ours`, so there is nothing to do.
    UpToDate,
    /// `ours` is part of `theirs`'s history, so no merge changeset is needed:
    /// `theirs` already contains everything. Move to it.
    FastForward(ChangesetId),
    /// The merge changeset, recorded.
    Merged(CreatedChangeset),
    /// The sides cannot be combined. Nothing was stored.
    Conflicts(Vec<Conflict>),
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// Merge `theirs` into `ours`.
    ///
    /// Fails with [`ServerError::MultipleMergeBases`] when the histories have
    /// merged each other, since there is then no single base to merge from.
    pub fn merge(&self, repo: &RepoId, request: MergeRequest) -> Result<MergeOutcome, ServerError> {
        let MergeRequest {
            ours,
            theirs,
            author,
            message,
            timestamp_secs,
        } = request;

        if self.is_ancestor(repo, &theirs, &ours)? {
            return Ok(MergeOutcome::UpToDate);
        }
        if self.is_ancestor(repo, &ours, &theirs)? {
            return Ok(MergeOutcome::FastForward(theirs));
        }

        let bases = self.merge_bases(repo, &ours, &theirs)?;
        let base_tree = match bases.as_slice() {
            [] => None,
            [only] => Some(self.tree_at(repo, only)?),
            _ => return Err(ServerError::MultipleMergeBases(bases)),
        };
        let our_tree = self.tree_at(repo, &ours)?;
        let their_tree = self.tree_at(repo, &theirs)?;

        let merged = match self.merge_trees(repo, base_tree, Some(our_tree), Some(their_tree))? {
            TreeMerge::Clean(tree) => tree,
            TreeMerge::Conflicts(conflicts) => return Ok(MergeOutcome::Conflicts(conflicts)),
        };

        // Even when `theirs` added nothing that `ours` lacks, the merge is
        // recorded, so history shows the two lines joined.
        let changes = self.changes_between(repo, Some(our_tree), Some(merged))?;
        let created = self.create_changeset(
            repo,
            NewChangeset {
                parents: vec![ours, theirs],
                changes,
                author,
                message,
                timestamp_secs,
            },
        )?;
        Ok(MergeOutcome::Merged(created))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::InMemoryServer;
    use crate::merge::ConflictKind;
    use crate::testutil::*;

    fn request(ours: ChangesetId, theirs: ChangesetId) -> MergeRequest {
        MergeRequest {
            ours,
            theirs,
            author: "merger".into(),
            message: "merge".into(),
            timestamp_secs: 42,
        }
    }

    fn files(server: &InMemoryServer, id: &ChangesetId) -> Vec<(String, String)> {
        contents(server, id)
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    #[test]
    fn a_clean_merge_records_both_parents_and_combines_the_work() {
        let server = InMemoryServer::in_memory();
        let fork = make(&server, &[], &[("shared", "s")], &[], "fork");
        let ours = make(&server, &[fork], &[("ours.txt", "o")], &[], "ours");
        let theirs = make(&server, &[fork], &[("theirs.txt", "t")], &[], "theirs");

        let MergeOutcome::Merged(created) = server.merge(&repo(), request(ours, theirs)).unwrap()
        else {
            panic!("expected a merge");
        };
        assert!(created.is_new);
        let merged = server
            .find_changeset(&repo(), &created.id)
            .unwrap()
            .unwrap();
        assert_eq!(merged.parents(), [ours, theirs]);
        assert_eq!(
            files(&server, &created.id),
            pairs(&[("ours.txt", "o"), ("shared", "s"), ("theirs.txt", "t")])
        );
        // Relative to `ours`, the only change is what `theirs` brought.
        assert_eq!(merged.changes().len(), 1);
        assert_eq!(merged.changes()[0].path().as_str(), "theirs.txt");
        assert_eq!(
            (merged.author(), merged.message(), merged.timestamp_secs()),
            ("merger", "merge", 42)
        );
    }

    #[test]
    fn edits_deletes_and_new_directories_all_come_across() {
        let server = InMemoryServer::in_memory();
        let fork = make(
            &server,
            &[],
            &[("a", "1"), ("b", "1"), ("c/d", "1")],
            &[],
            "fork",
        );
        let ours = make(&server, &[fork], &[("a", "ours")], &[], "ours");
        let theirs = make(
            &server,
            &[fork],
            &[("b", "theirs"), ("new/deep/file", "n")],
            &["c/d"],
            "theirs",
        );
        let MergeOutcome::Merged(created) = server.merge(&repo(), request(ours, theirs)).unwrap()
        else {
            panic!("expected a merge");
        };
        assert_eq!(
            files(&server, &created.id),
            pairs(&[("a", "ours"), ("b", "theirs"), ("new/deep/file", "n")])
        );
    }

    #[test]
    fn conflicts_are_returned_and_nothing_is_stored() {
        let server = InMemoryServer::in_memory();
        let fork = make(&server, &[], &[("f", "1")], &[], "fork");
        let ours = make(&server, &[fork], &[("f", "ours")], &[], "ours");
        let theirs = make(&server, &[fork], &[("f", "theirs")], &[], "theirs");
        let before = graftwood_store::ChangesetLog::scan(server.meta(), &repo(), 0, 100)
            .unwrap()
            .len();

        let MergeOutcome::Conflicts(conflicts) =
            server.merge(&repo(), request(ours, theirs)).unwrap()
        else {
            panic!("expected conflicts");
        };
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].kind(), ConflictKind::ModifyModify);
        let after = graftwood_store::ChangesetLog::scan(server.meta(), &repo(), 0, 100)
            .unwrap()
            .len();
        assert_eq!(before, after);
    }

    #[test]
    fn already_merged_work_is_up_to_date() {
        let server = InMemoryServer::in_memory();
        let a = make(&server, &[], &[("f", "1")], &[], "a");
        let b = make(&server, &[a], &[("f", "2")], &[], "b");
        assert_eq!(
            server.merge(&repo(), request(b, a)).unwrap(),
            MergeOutcome::UpToDate
        );
        assert_eq!(
            server.merge(&repo(), request(b, b)).unwrap(),
            MergeOutcome::UpToDate
        );
    }

    #[test]
    fn when_ours_is_behind_the_merge_is_a_fast_forward() {
        let server = InMemoryServer::in_memory();
        let a = make(&server, &[], &[("f", "1")], &[], "a");
        let b = make(&server, &[a], &[("f", "2")], &[], "b");
        assert_eq!(
            server.merge(&repo(), request(a, b)).unwrap(),
            MergeOutcome::FastForward(b)
        );
        // No merge changeset was made.
        assert_eq!(
            graftwood_store::ChangesetLog::scan(server.meta(), &repo(), 0, 100)
                .unwrap()
                .len(),
            2
        );
    }

    #[test]
    fn repeating_a_merge_returns_the_same_changeset() {
        let server = InMemoryServer::in_memory();
        let fork = make(&server, &[], &[("s", "s")], &[], "fork");
        let ours = make(&server, &[fork], &[("a", "1")], &[], "ours");
        let theirs = make(&server, &[fork], &[("b", "2")], &[], "theirs");
        let MergeOutcome::Merged(first) = server.merge(&repo(), request(ours, theirs)).unwrap()
        else {
            panic!()
        };
        let MergeOutcome::Merged(again) = server.merge(&repo(), request(ours, theirs)).unwrap()
        else {
            panic!()
        };
        assert!(first.is_new && !again.is_new);
        assert_eq!((first.id, first.seq), (again.id, again.seq));
    }

    #[test]
    fn a_merge_is_recorded_even_when_the_trees_end_up_equal() {
        let server = InMemoryServer::in_memory();
        let fork = make(&server, &[], &[("f", "1")], &[], "fork");
        // Both sides made the identical change in separate changesets.
        let ours = make(&server, &[fork], &[("f", "same")], &[], "ours");
        let theirs = make(&server, &[fork], &[("f", "same")], &[], "theirs");
        let MergeOutcome::Merged(created) = server.merge(&repo(), request(ours, theirs)).unwrap()
        else {
            panic!("expected a merge");
        };
        let merged = server
            .find_changeset(&repo(), &created.id)
            .unwrap()
            .unwrap();
        assert!(merged.changes().is_empty());
        assert_eq!(
            merged.parents(),
            [ours, theirs],
            "history still shows the join"
        );
    }

    #[test]
    fn histories_that_merged_each_other_have_no_single_base() {
        let server = InMemoryServer::in_memory();
        let root = make(&server, &[], &[("r", "r")], &[], "root");
        let a1 = make(&server, &[root], &[("a", "a")], &[], "a1");
        let b1 = make(&server, &[root], &[("b", "b")], &[], "b1");
        let m1 = make(&server, &[a1, b1], &[("b", "b")], &[], "m1");
        let m2 = make(&server, &[b1, a1], &[("a", "a")], &[], "m2");
        assert!(matches!(
            server.merge(&repo(), request(m1, m2)),
            Err(ServerError::MultipleMergeBases(bases)) if bases.len() == 2
        ));
    }

    #[test]
    fn unrelated_histories_merge_from_nothing() {
        let server = InMemoryServer::in_memory();
        let a = make(&server, &[], &[("a", "1")], &[], "a");
        let b = make(&server, &[], &[("b", "2")], &[], "b");
        let MergeOutcome::Merged(created) = server.merge(&repo(), request(a, b)).unwrap() else {
            panic!("expected a merge");
        };
        assert_eq!(
            files(&server, &created.id),
            pairs(&[("a", "1"), ("b", "2")])
        );

        let clash = make(&server, &[], &[("a", "different")], &[], "clash");
        assert!(matches!(
            server.merge(&repo(), request(a, clash)).unwrap(),
            MergeOutcome::Conflicts(c) if c[0].kind() == ConflictKind::AddAdd
        ));
    }

    #[test]
    fn the_merged_history_can_be_merged_into_again() {
        let server = InMemoryServer::in_memory();
        let fork = make(&server, &[], &[("s", "s")], &[], "fork");
        let main = make(&server, &[fork], &[("m", "1")], &[], "main");
        let feature = make(&server, &[fork], &[("f", "1")], &[], "feature");
        let MergeOutcome::Merged(first) = server.merge(&repo(), request(main, feature)).unwrap()
        else {
            panic!()
        };
        // The feature branch continues; merging it again brings only the new work.
        let more = make(&server, &[feature], &[("f2", "2")], &[], "more");
        let MergeOutcome::Merged(second) = server
            .merge(
                &repo(),
                MergeRequest {
                    message: "again".into(),
                    ..request(first.id, more)
                },
            )
            .unwrap()
        else {
            panic!()
        };
        assert_eq!(
            files(&server, &second.id),
            pairs(&[("f", "1"), ("f2", "2"), ("m", "1"), ("s", "s")])
        );
        let stored = server.find_changeset(&repo(), &second.id).unwrap().unwrap();
        assert_eq!(stored.changes().len(), 1, "only the new file");
    }
}
