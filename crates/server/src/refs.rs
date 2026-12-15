//! Moving and reading refs (task 3.5).
//!
//! Refs are deliberately rare: only `main` and `release/*` exist. Every other
//! piece of in-flight work is an unreferenced changeset, found by its ID. A
//! ref moves by compare-and-swap in the store, and each successful move is
//! recorded in the repository's ref-update log, which is what subscribers read
//! (task 3.12).
//!
//! `main` only ever moves forward. A move is accepted only if the new
//! changeset descends from the current one, so history is never discarded,
//! unless the caller explicitly forces it.

use graftwood_core::{ChangesetId, RefName, RepoId};
use graftwood_store::{BlobStore, CasOutcome, MetaStore, RefStore};

use crate::{Server, ServerError};

/// Whether `name` may be a ref: `main`, or `release/` followed by a name.
pub fn is_allowed_ref_name(name: &RefName) -> bool {
    let name = name.as_str();
    name == "main" || name.starts_with("release/")
}

/// How strictly a move is checked against the ref's current value.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MoveMode {
    /// The new changeset must descend from the current value.
    FastForwardOnly,
    /// Any existing changeset is accepted, even one that drops history.
    Force,
}

/// What happened to a ref move.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RefMove {
    /// The ref was changed. `seq` is its position in the ref-update log.
    Moved { seq: u64 },
    /// The ref already had the requested value. This includes a retry of a
    /// move that had already happened, so retrying is always safe.
    Unchanged,
    /// The ref did not have the expected value. `current` is what it has.
    Mismatch { current: Option<ChangesetId> },
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    fn check_ref_allowed(&self, name: &RefName) -> Result<(), ServerError> {
        if is_allowed_ref_name(name) {
            Ok(())
        } else {
            Err(ServerError::RefNotAllowed(name.clone()))
        }
    }

    /// The changeset a ref points at, if it exists.
    pub fn get_ref(
        &self,
        repo: &RepoId,
        name: &RefName,
    ) -> Result<Option<ChangesetId>, ServerError> {
        Ok(RefStore::get(self.meta(), repo, name)?)
    }

    /// Every ref in the repository, sorted by name.
    pub fn list_refs(&self, repo: &RepoId) -> Result<Vec<(RefName, ChangesetId)>, ServerError> {
        Ok(self.meta().list(repo)?)
    }

    /// Point `name` at `new`, if it currently holds `expected` (`None` means
    /// the ref must not exist yet, which creates it).
    ///
    /// Moving a ref to the value it already has is [`RefMove::Unchanged`], so a
    /// caller whose acknowledgement was lost can repeat the call safely.
    pub fn move_ref(
        &self,
        repo: &RepoId,
        name: &RefName,
        expected: Option<ChangesetId>,
        new: ChangesetId,
        mode: MoveMode,
    ) -> Result<RefMove, ServerError> {
        self.check_ref_allowed(name)?;
        self.generation_of(repo, &new)?; // the target must exist

        if mode == MoveMode::FastForwardOnly
            && let Some(current) = expected
            && !self.is_ancestor(repo, &current, &new)?
        {
            return Err(ServerError::NotFastForward { current, new });
        }

        let outcome = self
            .meta()
            .compare_and_swap(repo, name, expected, Some(new))?;
        Ok(match outcome {
            CasOutcome::Updated { seq } => RefMove::Moved { seq },
            CasOutcome::Unchanged => RefMove::Unchanged,
            // Already there: an earlier attempt of this same move succeeded.
            CasOutcome::Mismatch { current } if current == Some(new) => RefMove::Unchanged,
            CasOutcome::Mismatch { current } => RefMove::Mismatch { current },
        })
    }

    /// Delete a release ref, if it currently holds `expected`. `main` cannot
    /// be deleted.
    pub fn delete_ref(
        &self,
        repo: &RepoId,
        name: &RefName,
        expected: ChangesetId,
    ) -> Result<RefMove, ServerError> {
        self.check_ref_allowed(name)?;
        if name.as_str() == "main" {
            return Err(ServerError::RefNotDeletable(name.clone()));
        }
        Ok(
            match self
                .meta()
                .compare_and_swap(repo, name, Some(expected), None)?
            {
                CasOutcome::Updated { seq } => RefMove::Moved { seq },
                CasOutcome::Unchanged => RefMove::Unchanged,
                // Already deleted by an earlier attempt of this same call.
                CasOutcome::Mismatch { current: None } => RefMove::Unchanged,
                CasOutcome::Mismatch { current } => RefMove::Mismatch { current },
            },
        )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Barrier};
    use std::thread;

    use super::*;
    use crate::InMemoryServer;
    use crate::testutil::*;

    fn name(text: &str) -> RefName {
        RefName::new(text).unwrap()
    }

    fn node(server: &InMemoryServer, parents: &[ChangesetId], tag: &str) -> ChangesetId {
        commit_raw(server, parents, vec![file(&format!("{tag}.txt"), tag)], tag)
    }

    #[test]
    fn only_main_and_release_refs_are_allowed() {
        for ok in ["main", "release/1.0", "release/2/hotfix"] {
            assert!(is_allowed_ref_name(&name(ok)), "{ok}");
        }
        for bad in [
            "dev",
            "feature/x",
            "releases",
            "release",
            "mainline",
            "tags/v1",
            "agent/work-1",
        ] {
            assert!(!is_allowed_ref_name(&name(bad)), "{bad}");
        }
        let server = InMemoryServer::in_memory();
        let c = node(&server, &[], "c");
        let err = server
            .move_ref(&repo(), &name("dev"), None, c, MoveMode::FastForwardOnly)
            .unwrap_err();
        assert!(
            matches!(&err, ServerError::RefNotAllowed(n) if *n == name("dev")),
            "{err}"
        );
        assert!(server.get_ref(&repo(), &name("dev")).unwrap().is_none());
    }

    #[test]
    fn a_ref_is_created_then_moved_forward() {
        let server = InMemoryServer::in_memory();
        let (c1, main) = (node(&server, &[], "c1"), name("main"));
        let c2 = node(&server, &[c1], "c2");
        let ff = MoveMode::FastForwardOnly;

        assert_eq!(server.get_ref(&repo(), &main).unwrap(), None);
        assert_eq!(
            server.move_ref(&repo(), &main, None, c1, ff).unwrap(),
            RefMove::Moved { seq: 1 }
        );
        assert_eq!(server.get_ref(&repo(), &main).unwrap(), Some(c1));
        assert_eq!(
            server.move_ref(&repo(), &main, Some(c1), c2, ff).unwrap(),
            RefMove::Moved { seq: 2 }
        );
        assert_eq!(server.list_refs(&repo()).unwrap(), [(main.clone(), c2)]);
    }

    #[test]
    fn a_move_that_drops_history_is_refused_unless_forced() {
        let server = InMemoryServer::in_memory();
        let main = name("main");
        let root = node(&server, &[], "root");
        let kept = node(&server, &[root], "kept");
        let sibling = node(&server, &[root], "sibling");
        server
            .move_ref(&repo(), &main, None, kept, MoveMode::FastForwardOnly)
            .unwrap();

        let err = server
            .move_ref(
                &repo(),
                &main,
                Some(kept),
                sibling,
                MoveMode::FastForwardOnly,
            )
            .unwrap_err();
        assert!(
            matches!(err, ServerError::NotFastForward { current, new } if current == kept && new == sibling),
            "{err}"
        );
        assert_eq!(
            server.get_ref(&repo(), &main).unwrap(),
            Some(kept),
            "unchanged"
        );

        // Moving backwards is also dropping history.
        assert!(matches!(
            server.move_ref(&repo(), &main, Some(kept), root, MoveMode::FastForwardOnly),
            Err(ServerError::NotFastForward { .. })
        ));

        assert_eq!(
            server
                .move_ref(&repo(), &main, Some(kept), sibling, MoveMode::Force)
                .unwrap(),
            RefMove::Moved { seq: 2 }
        );
        assert_eq!(server.get_ref(&repo(), &main).unwrap(), Some(sibling));
    }

    #[test]
    fn a_stale_expected_value_is_a_mismatch_not_an_error() {
        let server = InMemoryServer::in_memory();
        let main = name("main");
        let c1 = node(&server, &[], "c1");
        let c2 = node(&server, &[c1], "c2");
        let c3 = node(&server, &[c2], "c3");
        let ff = MoveMode::FastForwardOnly;
        server.move_ref(&repo(), &main, None, c1, ff).unwrap();
        server.move_ref(&repo(), &main, Some(c1), c2, ff).unwrap();

        // The caller still thinks main is at c1.
        assert_eq!(
            server.move_ref(&repo(), &main, Some(c1), c3, ff).unwrap(),
            RefMove::Mismatch { current: Some(c2) }
        );
        // Or thinks it does not exist.
        assert_eq!(
            server.move_ref(&repo(), &main, None, c3, ff).unwrap(),
            RefMove::Mismatch { current: Some(c2) }
        );
        assert_eq!(server.get_ref(&repo(), &main).unwrap(), Some(c2));
    }

    #[test]
    fn the_target_must_exist() {
        let server = InMemoryServer::in_memory();
        let ghost = ChangesetId::from_bytes([5; 32]);
        assert!(matches!(
            server.move_ref(&repo(), &name("main"), None, ghost, MoveMode::Force),
            Err(ServerError::MissingChangeset(id)) if id == ghost
        ));
    }

    #[test]
    fn repeating_a_move_is_unchanged() {
        let server = InMemoryServer::in_memory();
        let main = name("main");
        let c1 = node(&server, &[], "c1");
        let c2 = node(&server, &[c1], "c2");
        let ff = MoveMode::FastForwardOnly;
        server.move_ref(&repo(), &main, None, c1, ff).unwrap();
        assert_eq!(
            server.move_ref(&repo(), &main, Some(c1), c2, ff).unwrap(),
            RefMove::Moved { seq: 2 }
        );
        // The same call again: the ref is already where it asked to put it.
        assert_eq!(
            server.move_ref(&repo(), &main, Some(c1), c2, ff).unwrap(),
            RefMove::Unchanged
        );
        assert_eq!(
            server.move_ref(&repo(), &main, Some(c2), c2, ff).unwrap(),
            RefMove::Unchanged
        );
        assert_eq!(
            server.meta().ref_updates(&repo(), 0, 10).unwrap().len(),
            2,
            "no extra log entries"
        );
    }

    #[test]
    fn a_move_whose_acknowledgement_was_lost_can_be_retried() {
        let server = faulty_server();
        let main = name("main");
        let c1 = commit_raw_faulty(&server, &[], "c1");
        let ff = MoveMode::FastForwardOnly;

        server.meta().fail_swap_after.store(1, Ordering::SeqCst);
        assert!(server.move_ref(&repo(), &main, None, c1, ff).is_err());
        assert_eq!(
            server.get_ref(&repo(), &main).unwrap(),
            Some(c1),
            "it did happen"
        );

        assert_eq!(
            server.move_ref(&repo(), &main, None, c1, ff).unwrap(),
            RefMove::Unchanged
        );
    }

    fn commit_raw_faulty(server: &FaultyServer, parents: &[ChangesetId], tag: &str) -> ChangesetId {
        use graftwood_core::Changeset;
        use graftwood_store::ChangesetLog;
        let cs = Changeset::new(
            parents.to_vec(),
            vec![file("f", tag)],
            "t".into(),
            tag.into(),
            1,
        )
        .unwrap();
        server.meta().append(&repo(), &cs).unwrap().entry.id
    }

    #[test]
    fn release_refs_can_be_deleted_but_main_cannot() {
        let server = InMemoryServer::in_memory();
        let c1 = node(&server, &[], "c1");
        let c2 = node(&server, &[c1], "c2");
        let (main, rel) = (name("main"), name("release/1.0"));
        let ff = MoveMode::FastForwardOnly;
        server.move_ref(&repo(), &main, None, c1, ff).unwrap();
        server.move_ref(&repo(), &rel, None, c1, ff).unwrap();

        assert!(matches!(
            server.delete_ref(&repo(), &main, c1),
            Err(ServerError::RefNotDeletable(_))
        ));
        assert_eq!(server.get_ref(&repo(), &main).unwrap(), Some(c1));

        // Wrong expected value.
        assert_eq!(
            server.delete_ref(&repo(), &rel, c2).unwrap(),
            RefMove::Mismatch { current: Some(c1) }
        );
        assert!(matches!(
            server.delete_ref(&repo(), &rel, c1).unwrap(),
            RefMove::Moved { .. }
        ));
        assert_eq!(server.get_ref(&repo(), &rel).unwrap(), None);
        // Deleting again is a retry, not an error.
        assert_eq!(
            server.delete_ref(&repo(), &rel, c1).unwrap(),
            RefMove::Unchanged
        );
    }

    #[test]
    fn moves_are_recorded_in_the_update_log() {
        let server = InMemoryServer::in_memory();
        let c1 = node(&server, &[], "c1");
        let c2 = node(&server, &[c1], "c2");
        let ff = MoveMode::FastForwardOnly;
        server
            .move_ref(&repo(), &name("main"), None, c1, ff)
            .unwrap();
        server
            .move_ref(&repo(), &name("release/1"), None, c1, ff)
            .unwrap();
        server
            .move_ref(&repo(), &name("main"), Some(c1), c2, ff)
            .unwrap();
        // Refused and mismatched moves leave no entry.
        let _ = server.move_ref(&repo(), &name("main"), Some(c1), c2, ff);
        let _ = server.move_ref(&repo(), &name("dev"), None, c1, ff);

        let log = server.meta().ref_updates(&repo(), 0, 100).unwrap();
        let summary: Vec<(&str, Option<ChangesetId>, Option<ChangesetId>)> = log
            .iter()
            .map(|u| (u.name.as_str(), u.old, u.new))
            .collect();
        assert_eq!(
            summary,
            [
                ("main", None, Some(c1)),
                ("release/1", None, Some(c1)),
                ("main", Some(c1), Some(c2)),
            ]
        );
    }

    #[test]
    fn racing_moves_have_exactly_one_winner() {
        let server = Arc::new(InMemoryServer::in_memory());
        let base = node(&server, &[], "base");
        server
            .move_ref(
                &repo(),
                &name("main"),
                None,
                base,
                MoveMode::FastForwardOnly,
            )
            .unwrap();
        let candidates: Vec<ChangesetId> = (0..8)
            .map(|i| node(&server, &[base], &format!("candidate {i}")))
            .collect();

        let barrier = Arc::new(Barrier::new(8));
        let handles: Vec<_> = candidates
            .iter()
            .map(|&c| {
                let (server, barrier) = (Arc::clone(&server), Arc::clone(&barrier));
                thread::spawn(move || {
                    barrier.wait();
                    (
                        c,
                        server
                            .move_ref(
                                &repo(),
                                &name("main"),
                                Some(base),
                                c,
                                MoveMode::FastForwardOnly,
                            )
                            .unwrap(),
                    )
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();

        let winners: Vec<_> = results
            .iter()
            .filter(|(_, m)| matches!(m, RefMove::Moved { .. }))
            .collect();
        assert_eq!(winners.len(), 1);
        let winner = winners[0].0;
        for (_, outcome) in &results {
            if let RefMove::Mismatch { current } = outcome {
                assert_eq!(*current, Some(winner));
            }
        }
        assert_eq!(
            server.get_ref(&repo(), &name("main")).unwrap(),
            Some(winner)
        );
    }
}
