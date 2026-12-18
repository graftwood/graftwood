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

use std::time::{Duration, Instant};

use graftwood_core::{ChangesetId, RefName, RepoId};
use graftwood_store::{BlobStore, CasOutcome, MetaStore, RefStore, RefUpdate};

use crate::gate::{GateRequest, Verdict};
use crate::{Server, ServerError};

pub use graftwood_proto::{MoveMode, RefMove};

/// Whether `name` may be a ref: `main`, or `release/` followed by a name.
pub fn is_allowed_ref_name(name: &RefName) -> bool {
    let name = name.as_str();
    name == "main" || name.starts_with("release/")
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    fn check_ref_allowed(&self, name: &RefName) -> Result<(), ServerError> {
        if is_allowed_ref_name(name) {
            Ok(())
        } else {
            Err(ServerError::RefNotAllowed(name.clone()))
        }
    }

    /// Ask the gate, if there is one, whether this move may happen.
    fn consult_gate(
        &self,
        repo: &RepoId,
        name: &RefName,
        old: Option<ChangesetId>,
        new: Option<ChangesetId>,
    ) -> Result<(), ServerError> {
        let Some(gate) = &self.gate else {
            return Ok(());
        };
        match gate.check(&GateRequest {
            repo,
            name,
            old,
            new,
        }) {
            Verdict::Allow => Ok(()),
            Verdict::Deny(reason) => Err(ServerError::RefGate {
                refused: true,
                reason,
            }),
            Verdict::Unavailable(reason) => Err(ServerError::RefGate {
                refused: false,
                reason,
            }),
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

        // A move that already happened is not asked about again, so a retry of
        // a move the gate allowed cannot be refused by a gate that has since
        // changed its mind.
        let current = self.get_ref(repo, name)?;
        if current != Some(new) {
            self.consult_gate(repo, name, current, Some(new))?;
        }
        let outcome = self
            .meta()
            .compare_and_swap(repo, name, expected, Some(new))?;
        Ok(match outcome {
            CasOutcome::Updated { seq } => {
                self.ref_signal().notify();
                RefMove::Moved { seq }
            }
            CasOutcome::Unchanged => RefMove::Unchanged,
            // Already there: an earlier attempt of this same move succeeded.
            CasOutcome::Mismatch { current } if current == Some(new) => RefMove::Unchanged,
            CasOutcome::Mismatch { current } => RefMove::Mismatch { current },
        })
    }

    /// Ref updates after position `after_seq` in the repository's update log,
    /// oldest first, up to `limit`. Pass 0 to start from the beginning, and the
    /// `seq` of the last update seen to continue from there. Each move is
    /// reported once and in order, so a subscriber that remembers the last
    /// `seq` never misses or repeats one.
    pub fn ref_updates(
        &self,
        repo: &RepoId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<RefUpdate>, ServerError> {
        let limit = limit.clamp(1, self.limits().max_ref_updates_page.max(1));
        Ok(RefStore::ref_updates(self.meta(), repo, after_seq, limit)?)
    }

    /// Like [`ref_updates`](Self::ref_updates), but if there is nothing yet,
    /// wait up to `timeout` (capped by the server's limit) for a ref to move.
    /// Returns an empty list if the time runs out first, and the caller
    /// simply calls again. This is how CI learns that `main` moved without
    /// polling.
    ///
    /// A move made through this server wakes the wait immediately. Moves made
    /// by another server sharing the same store are noticed within a short
    /// polling interval.
    pub fn wait_for_ref_updates(
        &self,
        repo: &RepoId,
        after_seq: u64,
        limit: usize,
        timeout: Duration,
    ) -> Result<Vec<RefUpdate>, ServerError> {
        const RECHECK: Duration = Duration::from_millis(200);
        let deadline = Instant::now() + timeout.min(self.limits().max_wait);
        loop {
            // Read the counter before the store: a move in between changes it,
            // so the wait below returns at once instead of missing it.
            let seen = self.ref_signal().current();
            let updates = self.ref_updates(repo, after_seq, limit)?;
            if !updates.is_empty() {
                return Ok(updates);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Ok(updates);
            }
            self.ref_signal().wait_changed(seen, remaining.min(RECHECK));
        }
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
        if self.get_ref(repo, name)?.is_some() {
            self.consult_gate(repo, name, Some(expected), None)?;
        }
        Ok(
            match self
                .meta()
                .compare_and_swap(repo, name, Some(expected), None)?
            {
                CasOutcome::Updated { seq } => {
                    self.ref_signal().notify();
                    RefMove::Moved { seq }
                }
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

#[cfg(test)]
mod subscription_tests {
    use std::sync::Arc;
    use std::thread;
    use std::time::{Duration, Instant};

    use graftwood_store::MemoryStore;

    use super::*;
    use crate::testutil::*;
    use crate::{InMemoryServer, Limits, Server};

    fn name(text: &str) -> RefName {
        RefName::new(text).unwrap()
    }

    fn node(server: &InMemoryServer, parents: &[ChangesetId], tag: &str) -> ChangesetId {
        commit_raw(server, parents, vec![file(&format!("{tag}.txt"), tag)], tag)
    }

    /// A chain of changesets and `main` moved along it, returning the changesets.
    fn advance_main(server: &InMemoryServer, count: usize) -> Vec<ChangesetId> {
        let mut ids: Vec<ChangesetId> = Vec::new();
        for i in 0..count {
            let parents: Vec<ChangesetId> = ids.last().copied().into_iter().collect();
            let id = node(server, &parents, &format!("m{i}"));
            let expected = ids.last().copied();
            server
                .move_ref(
                    &repo(),
                    &name("main"),
                    expected,
                    id,
                    MoveMode::FastForwardOnly,
                )
                .unwrap();
            ids.push(id);
        }
        ids
    }

    #[test]
    fn updates_can_be_read_from_any_position() {
        let server = InMemoryServer::in_memory();
        let ids = advance_main(&server, 5);
        let all = server.ref_updates(&repo(), 0, 100).unwrap();
        assert_eq!(all.len(), 5);
        assert_eq!(all[4].new, Some(ids[4]));

        let tail = server.ref_updates(&repo(), 3, 100).unwrap();
        assert_eq!(tail.iter().map(|u| u.seq).collect::<Vec<_>>(), [4, 5]);
        assert_eq!(server.ref_updates(&repo(), 1, 2).unwrap().len(), 2);
        assert!(server.ref_updates(&repo(), 5, 10).unwrap().is_empty());
    }

    #[test]
    fn waiting_returns_at_once_when_updates_already_exist() {
        let server = InMemoryServer::in_memory();
        advance_main(&server, 2);
        let started = Instant::now();
        let got = server
            .wait_for_ref_updates(&repo(), 0, 10, Duration::from_secs(30))
            .unwrap();
        assert_eq!(got.len(), 2);
        assert!(started.elapsed() < Duration::from_secs(2));
    }

    #[test]
    fn waiting_gives_up_with_nothing_after_the_timeout() {
        let server = InMemoryServer::in_memory();
        advance_main(&server, 1);
        let started = Instant::now();
        let got = server
            .wait_for_ref_updates(&repo(), 1, 10, Duration::from_millis(250))
            .unwrap();
        assert!(got.is_empty());
        let elapsed = started.elapsed();
        assert!(elapsed >= Duration::from_millis(250), "{elapsed:?}");
        assert!(elapsed < Duration::from_secs(3), "{elapsed:?}");
    }

    #[test]
    fn a_waiter_wakes_when_a_ref_moves() {
        let server = Arc::new(InMemoryServer::in_memory());
        let first = node(&server, &[], "first");
        server
            .move_ref(
                &repo(),
                &name("main"),
                None,
                first,
                MoveMode::FastForwardOnly,
            )
            .unwrap();

        let waiter = {
            let server = Arc::clone(&server);
            thread::spawn(move || {
                let started = Instant::now();
                let got = server
                    .wait_for_ref_updates(&repo(), 1, 10, Duration::from_secs(20))
                    .unwrap();
                (got, started.elapsed())
            })
        };
        thread::sleep(Duration::from_millis(150));
        let second = node(&server, &[first], "second");
        server
            .move_ref(
                &repo(),
                &name("main"),
                Some(first),
                second,
                MoveMode::FastForwardOnly,
            )
            .unwrap();

        let (got, waited) = waiter.join().unwrap();
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].new, Some(second));
        assert!(waited < Duration::from_secs(5), "woke after {waited:?}");
    }

    #[test]
    fn a_waiter_notices_moves_made_through_another_server_on_the_same_store() {
        // Two server instances over one store, as two processes would be.
        let store = Arc::new(MemoryStore::new());
        let a = Arc::new(Server::new(Arc::clone(&store), Arc::clone(&store)));
        let b = Server::new(Arc::clone(&store), Arc::clone(&store));
        let c = commit_raw_on(&b, "c");

        let waiter = {
            let a = Arc::clone(&a);
            thread::spawn(move || {
                let started = Instant::now();
                let got = a
                    .wait_for_ref_updates(&repo(), 0, 10, Duration::from_secs(20))
                    .unwrap();
                (got, started.elapsed())
            })
        };
        thread::sleep(Duration::from_millis(100));
        b.move_ref(&repo(), &name("main"), None, c, MoveMode::FastForwardOnly)
            .unwrap();

        let (got, waited) = waiter.join().unwrap();
        assert_eq!(got.len(), 1);
        assert!(waited < Duration::from_secs(5), "noticed after {waited:?}");
    }

    fn commit_raw_on(
        server: &Server<Arc<MemoryStore>, Arc<MemoryStore>>,
        tag: &str,
    ) -> ChangesetId {
        use graftwood_core::Changeset;
        use graftwood_store::ChangesetLog;
        let cs = Changeset::new(vec![], vec![file("f", tag)], "t".into(), tag.into(), 1).unwrap();
        server.meta().append(&repo(), &cs).unwrap().entry.id
    }

    #[test]
    fn every_waiter_wakes() {
        let server = Arc::new(InMemoryServer::in_memory());
        let c = node(&server, &[], "c");
        let waiters: Vec<_> = (0..5)
            .map(|_| {
                let server = Arc::clone(&server);
                thread::spawn(move || {
                    server
                        .wait_for_ref_updates(&repo(), 0, 10, Duration::from_secs(20))
                        .unwrap()
                        .len()
                })
            })
            .collect();
        thread::sleep(Duration::from_millis(150));
        server
            .move_ref(&repo(), &name("main"), None, c, MoveMode::FastForwardOnly)
            .unwrap();
        for waiter in waiters {
            assert_eq!(waiter.join().unwrap(), 1);
        }
    }

    #[test]
    fn a_subscriber_sees_every_update_once_and_in_order() {
        let server = Arc::new(InMemoryServer::in_memory());
        const MOVES: usize = 12;

        let consumer = {
            let server = Arc::clone(&server);
            thread::spawn(move || {
                let mut seen = Vec::new();
                let mut position = 0;
                while seen.len() < MOVES {
                    let updates = server
                        .wait_for_ref_updates(&repo(), position, 3, Duration::from_secs(20))
                        .unwrap();
                    assert!(!updates.is_empty(), "timed out");
                    for update in updates {
                        assert_eq!(update.seq, position + 1, "no gaps and no repeats");
                        position = update.seq;
                        seen.push(update);
                    }
                }
                seen
            })
        };
        let ids = advance_main(&server, MOVES);
        let seen = consumer.join().unwrap();
        assert_eq!(seen.iter().map(|u| u.new.unwrap()).collect::<Vec<_>>(), ids);
    }

    #[test]
    fn deleting_a_ref_is_an_update_subscribers_hear_about() {
        let server = InMemoryServer::in_memory();
        let c = node(&server, &[], "c");
        let release = name("release/1.0");
        server
            .move_ref(&repo(), &release, None, c, MoveMode::FastForwardOnly)
            .unwrap();
        let before = server.ref_signal().current();
        server.delete_ref(&repo(), &release, c).unwrap();
        assert_eq!(server.ref_signal().current(), before + 1);

        let updates = server
            .wait_for_ref_updates(&repo(), 1, 10, Duration::from_secs(5))
            .unwrap();
        assert_eq!(updates.len(), 1);
        assert_eq!((updates[0].old, updates[0].new), (Some(c), None));
    }

    #[test]
    fn the_wait_is_capped_by_the_servers_limit() {
        let server = InMemoryServer::in_memory().with_limits(Limits {
            max_wait: Duration::from_millis(200),
            ..Limits::default()
        });
        let started = Instant::now();
        let got = server
            .wait_for_ref_updates(&repo(), 0, 10, Duration::from_secs(3600))
            .unwrap();
        assert!(got.is_empty());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn failed_and_repeated_moves_do_not_wake_anyone() {
        let server = InMemoryServer::in_memory();
        let ids = advance_main(&server, 2);
        let before = server.ref_signal().current();
        // A mismatch, a repeat, and a refused name: none changes a ref.
        let _ = server.move_ref(
            &repo(),
            &name("main"),
            Some(ids[0]),
            ids[1],
            MoveMode::FastForwardOnly,
        );
        let _ = server.move_ref(
            &repo(),
            &name("main"),
            Some(ids[1]),
            ids[1],
            MoveMode::FastForwardOnly,
        );
        let _ = server.move_ref(&repo(), &name("dev"), None, ids[1], MoveMode::Force);
        assert_eq!(server.ref_signal().current(), before);
    }
}
