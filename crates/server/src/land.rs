//! Landing changes on a ref (task 3.6, ADR 0018).
//!
//! This is the main workflow at agent scale. Many agents work at once, each on
//! a changeset (or a short stack) based on whatever `main` was when it started.
//! By the time one finishes, `main` has moved. There is no merge queue and no
//! global lock. To land, the server:
//!
//! 1. reads where the target ref points now,
//! 2. rebases the work onto it (see [`Server::rebase_stack`]), which fails only
//!    if the work genuinely conflicts with what landed in the meantime, and
//! 3. moves the ref with a compare-and-swap, expecting the value it read.
//!
//! If another landing moved the ref between steps 1 and 3 the swap fails, and
//! the server starts again from the new value. Nothing is lost and nothing is
//! applied twice, because each rebase is a deterministic function of its
//! inputs. Landing the same work twice, including a retry after a lost
//! acknowledgement, finds its work already in the target and reports that.

use graftwood_core::{ChangesetId, RefName, RepoId};
use graftwood_store::{BlobStore, MetaStore};

use crate::merge::Conflict;
use crate::rebase::StackRebase;
use crate::{MoveMode, RefMove, Server, ServerError};

/// How many times a landing starts over after losing a race before giving up.
const MAX_ATTEMPTS: u32 = 10;

/// What landing did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LandOutcome {
    /// The target now points at `tip`. `rebased` changesets were recreated on
    /// top of the target's previous value (zero when the work already sat on
    /// it, which makes the move a plain fast-forward). `attempts` counts how
    /// many times it had to start over, plus one.
    Landed {
        tip: ChangesetId,
        rebased: usize,
        attempts: u32,
    },
    /// The target already contains this work, either because the changesets
    /// are part of its history or because its files already show every one of
    /// their changes. `head` is where the target points. This is also what a
    /// retry of a landing that succeeded reports.
    AlreadyLanded { head: ChangesetId },
    /// The work conflicts with what is on the target. Nothing was moved.
    /// `at` is the changeset of the stack that conflicts.
    Conflicts {
        at: ChangesetId,
        conflicts: Vec<Conflict>,
    },
    /// Other landings kept moving the target faster than this one could
    /// follow. Nothing was moved and trying again is safe.
    Contended { attempts: u32 },
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// Land the changeset `tip` (and any of its first-parent ancestors that
    /// the target does not already have) on `target`.
    ///
    /// If `target` does not exist yet it is created and points at `tip`.
    pub fn land(
        &self,
        repo: &RepoId,
        tip: &ChangesetId,
        target: &RefName,
    ) -> Result<LandOutcome, ServerError> {
        if !crate::is_allowed_ref_name(target) {
            return Err(ServerError::RefNotAllowed(target.clone()));
        }
        self.generation_of(repo, tip)?;

        for attempt in 1..=MAX_ATTEMPTS {
            let Some(head) = self.get_ref(repo, target)? else {
                match self.move_ref(repo, target, None, *tip, MoveMode::FastForwardOnly)? {
                    RefMove::Moved { .. } | RefMove::Unchanged => {
                        return Ok(LandOutcome::Landed {
                            tip: *tip,
                            rebased: 0,
                            attempts: attempt,
                        });
                    }
                    RefMove::Mismatch { .. } => continue, // created by someone else
                }
            };

            let (new_tip, rebased) = match self.rebase_stack(repo, tip, &head)? {
                StackRebase::AlreadyIncluded | StackRebase::NothingToApply => {
                    return Ok(LandOutcome::AlreadyLanded { head });
                }
                StackRebase::Conflicts { at, conflicts } => {
                    return Ok(LandOutcome::Conflicts { at, conflicts });
                }
                StackRebase::Rebased { tip, rebased } => (tip, rebased),
            };

            match self.move_ref(repo, target, Some(head), new_tip, MoveMode::FastForwardOnly)? {
                RefMove::Moved { .. } | RefMove::Unchanged => {
                    return Ok(LandOutcome::Landed {
                        tip: new_tip,
                        rebased,
                        attempts: attempt,
                    });
                }
                // Someone else landed first. Start again from where it is now.
                RefMove::Mismatch { .. } => {}
            }
        }
        Ok(LandOutcome::Contended {
            attempts: MAX_ATTEMPTS,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Barrier};
    use std::thread;

    use graftwood_store::{ChangesetLog, RefStore};

    use super::*;
    use crate::InMemoryServer;
    use crate::merge::ConflictKind;
    use crate::testutil::*;

    fn main_ref() -> RefName {
        RefName::new("main").unwrap()
    }

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    fn landed(outcome: LandOutcome) -> (ChangesetId, usize, u32) {
        match outcome {
            LandOutcome::Landed {
                tip,
                rebased,
                attempts,
            } => (tip, rebased, attempts),
            other => panic!("expected a landing, got {other:?}"),
        }
    }

    #[test]
    fn landing_on_a_missing_ref_creates_it() {
        let server = InMemoryServer::in_memory();
        let first = make(&server, &[], &[("f", "1")], &[], "first");
        let (tip, rebased, _) = landed(server.land(&repo(), &first, &main_ref()).unwrap());
        assert_eq!((tip, rebased), (first, 0));
        assert_eq!(server.get_ref(&repo(), &main_ref()).unwrap(), Some(first));
    }

    #[test]
    fn work_based_on_the_current_head_is_a_plain_fast_forward() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("f", "1")], &[], "base");
        server.land(&repo(), &base, &main_ref()).unwrap();
        let work = make(&server, &[base], &[("g", "2")], &[], "work");
        let (tip, rebased, attempts) = landed(server.land(&repo(), &work, &main_ref()).unwrap());
        assert_eq!((tip, rebased, attempts), (work, 0, 1));
        assert_eq!(server.get_ref(&repo(), &main_ref()).unwrap(), Some(work));
    }

    #[test]
    fn work_based_on_a_stale_head_is_rebased_and_landed() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("shared", "s")], &[], "base");
        server.land(&repo(), &base, &main_ref()).unwrap();
        // Two agents start from `base`. One lands first.
        let a = make(&server, &[base], &[("from-a", "a")], &[], "agent a");
        let b = make(&server, &[base], &[("from-b", "b")], &[], "agent b");
        server.land(&repo(), &a, &main_ref()).unwrap();

        let (tip, rebased, _) = landed(server.land(&repo(), &b, &main_ref()).unwrap());
        assert_eq!(rebased, 1);
        assert_ne!(tip, b, "the landed changeset is the rebased copy");
        assert_eq!(server.get_ref(&repo(), &main_ref()).unwrap(), Some(tip));
        assert_eq!(
            contents(&server, &tip),
            pairs(&[("from-a", "a"), ("from-b", "b"), ("shared", "s")])
        );
        // History is linear: b's work sits on top of a.
        let landed_b = server.find_changeset(&repo(), &tip).unwrap().unwrap();
        assert_eq!(landed_b.parents(), [a]);
        assert_eq!(landed_b.message(), "agent b");
    }

    #[test]
    fn a_whole_stack_is_landed_at_once() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("s", "s")], &[], "base");
        server.land(&repo(), &base, &main_ref()).unwrap();
        let moved = make(&server, &[base], &[("moved", "m")], &[], "moved");
        server.land(&repo(), &moved, &main_ref()).unwrap();

        let c1 = make(&server, &[base], &[("one", "1")], &[], "c1");
        let c2 = make(&server, &[c1], &[("two", "2")], &[], "c2");
        let (tip, rebased, _) = landed(server.land(&repo(), &c2, &main_ref()).unwrap());
        assert_eq!(rebased, 2);
        assert_eq!(
            contents(&server, &tip),
            pairs(&[("moved", "m"), ("one", "1"), ("s", "s"), ("two", "2")])
        );
    }

    #[test]
    fn conflicting_work_is_not_landed() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("f", "1")], &[], "base");
        server.land(&repo(), &base, &main_ref()).unwrap();
        let a = make(&server, &[base], &[("f", "a")], &[], "a");
        let b = make(&server, &[base], &[("f", "b")], &[], "b");
        server.land(&repo(), &a, &main_ref()).unwrap();

        let LandOutcome::Conflicts { at, conflicts } =
            server.land(&repo(), &b, &main_ref()).unwrap()
        else {
            panic!("expected conflicts");
        };
        assert_eq!(at, b);
        assert_eq!(conflicts[0].kind(), ConflictKind::ModifyModify);
        assert_eq!(
            server.get_ref(&repo(), &main_ref()).unwrap(),
            Some(a),
            "unchanged"
        );
    }

    #[test]
    fn landing_the_same_work_again_reports_it_already_landed() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("s", "s")], &[], "base");
        server.land(&repo(), &base, &main_ref()).unwrap();
        let a = make(&server, &[base], &[("a", "a")], &[], "a");
        let b = make(&server, &[base], &[("b", "b")], &[], "b");
        server.land(&repo(), &a, &main_ref()).unwrap();
        let (rebased_b, ..) = landed(server.land(&repo(), &b, &main_ref()).unwrap());

        // The original, the rebased copy, and an older ancestor are all in main.
        for already in [b, rebased_b, a, base] {
            assert_eq!(
                server.land(&repo(), &already, &main_ref()).unwrap(),
                LandOutcome::AlreadyLanded { head: rebased_b }
            );
        }
        assert_eq!(
            server.get_ref(&repo(), &main_ref()).unwrap(),
            Some(rebased_b)
        );
    }

    #[test]
    fn a_landing_whose_acknowledgement_was_lost_is_recognized_on_retry() {
        let server = faulty_server();
        let base = make(&server, &[], &[("s", "s")], &[], "base");
        server.land(&repo(), &base, &main_ref()).unwrap();
        let a = make(&server, &[base], &[("a", "a")], &[], "a");
        let b = make(&server, &[base], &[("b", "b")], &[], "b");
        server.land(&repo(), &a, &main_ref()).unwrap();

        // b needs a rebase, the ref moves, and the caller is told it failed.
        server.meta().fail_swap_after.store(1, Ordering::SeqCst);
        assert!(server.land(&repo(), &b, &main_ref()).is_err());
        let head = server.get_ref(&repo(), &main_ref()).unwrap().unwrap();
        assert_ne!(head, a, "it did land");

        // The retry finds b's work in main and does nothing more.
        let before = server.meta().scan(&repo(), 0, 1000).unwrap().len();
        assert_eq!(
            server.land(&repo(), &b, &main_ref()).unwrap(),
            LandOutcome::AlreadyLanded { head }
        );
        assert_eq!(server.meta().scan(&repo(), 0, 1000).unwrap().len(), before);
    }

    #[test]
    fn losing_a_race_starts_over_from_the_new_head() {
        let server = faulty_server();
        let base = make(&server, &[], &[("s", "s")], &[], "base");
        server.land(&repo(), &base, &main_ref()).unwrap();
        let work = make(&server, &[base], &[("w", "w")], &[], "work");

        // The first two swaps lose, as if two other landings got in first.
        server.meta().lose_swaps.store(2, Ordering::SeqCst);
        let (tip, _, attempts) = landed(server.land(&repo(), &work, &main_ref()).unwrap());
        assert_eq!(attempts, 3);
        assert_eq!(server.get_ref(&repo(), &main_ref()).unwrap(), Some(tip));
    }

    #[test]
    fn giving_up_after_too_many_lost_races_moves_nothing() {
        let server = faulty_server();
        let base = make(&server, &[], &[("s", "s")], &[], "base");
        server.land(&repo(), &base, &main_ref()).unwrap();
        let work = make(&server, &[base], &[("w", "w")], &[], "work");
        server.meta().lose_swaps.store(1000, Ordering::SeqCst);
        assert_eq!(
            server.land(&repo(), &work, &main_ref()).unwrap(),
            LandOutcome::Contended {
                attempts: MAX_ATTEMPTS
            }
        );
        assert_eq!(server.get_ref(&repo(), &main_ref()).unwrap(), Some(base));
        // Trying again once the contention clears works.
        server.meta().lose_swaps.store(0, Ordering::SeqCst);
        assert!(matches!(
            server.land(&repo(), &work, &main_ref()).unwrap(),
            LandOutcome::Landed { .. }
        ));
    }

    #[test]
    fn a_merge_changeset_on_the_current_head_lands_as_a_fast_forward() {
        use crate::{MergeOutcome, MergeRequest};
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("s", "s")], &[], "base");
        server.land(&repo(), &base, &main_ref()).unwrap();
        // Two branches grow from the head, and are merged.
        let a = make(&server, &[base], &[("a", "1")], &[], "a");
        let b = make(&server, &[base], &[("b", "2")], &[], "b");
        let MergeOutcome::Merged(merged) = server
            .merge(
                &repo(),
                MergeRequest {
                    ours: a,
                    theirs: b,
                    author: "m".into(),
                    message: "merge".into(),
                    timestamp_secs: 1,
                },
            )
            .unwrap()
        else {
            panic!("expected a merge");
        };

        // main has not moved, so nothing needs replaying, merge or not.
        let (tip, rebased, _) = landed(server.land(&repo(), &merged.id, &main_ref()).unwrap());
        assert_eq!((tip, rebased), (merged.id, 0));
        assert_eq!(
            contents(&server, &tip),
            pairs(&[("a", "1"), ("b", "2"), ("s", "s")])
        );
    }

    #[test]
    fn a_merge_changeset_that_would_have_to_move_is_refused() {
        use crate::{MergeOutcome, MergeRequest};
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("s", "s")], &[], "base");
        server.land(&repo(), &base, &main_ref()).unwrap();
        let a = make(&server, &[base], &[("a", "1")], &[], "a");
        let b = make(&server, &[base], &[("b", "2")], &[], "b");
        let MergeOutcome::Merged(merged) = server
            .merge(
                &repo(),
                MergeRequest {
                    ours: a,
                    theirs: b,
                    author: "m".into(),
                    message: "merge".into(),
                    timestamp_secs: 1,
                },
            )
            .unwrap()
        else {
            panic!("expected a merge");
        };
        // main moves on, so the merge would have to be replayed, which it
        // cannot be. The caller is told, and main is not touched.
        let moved = make(&server, &[base], &[("m", "m")], &[], "main moved");
        server.land(&repo(), &moved, &main_ref()).unwrap();
        assert!(matches!(
            server.land(&repo(), &merged.id, &main_ref()),
            Err(ServerError::CannotRebase { .. })
        ));
        assert_eq!(server.get_ref(&repo(), &main_ref()).unwrap(), Some(moved));
    }

    #[test]
    fn only_allowed_refs_and_existing_changesets_can_be_landed() {
        let server = InMemoryServer::in_memory();
        let c = make(&server, &[], &[("f", "1")], &[], "c");
        assert!(matches!(
            server.land(&repo(), &c, &RefName::new("dev").unwrap()),
            Err(ServerError::RefNotAllowed(_))
        ));
        let ghost = ChangesetId::from_bytes([8; 32]);
        assert!(matches!(
            server.land(&repo(), &ghost, &main_ref()),
            Err(ServerError::MissingChangeset(_))
        ));
        assert!(
            server
                .land(&repo(), &c, &RefName::new("release/1.0").unwrap())
                .is_ok()
        );
    }

    #[test]
    fn many_agents_landing_independent_work_at_once_all_succeed() {
        let server = Arc::new(InMemoryServer::in_memory());
        let base = make(&*server, &[], &[("shared", "s")], &[], "base");
        server.land(&repo(), &base, &main_ref()).unwrap();

        let barrier = Arc::new(Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|i| {
                let (server, barrier) = (Arc::clone(&server), Arc::clone(&barrier));
                thread::spawn(move || {
                    // Every agent starts from the same base, as if it began before any landed.
                    let work = make(
                        &*server,
                        &[base],
                        &[(&format!("agent-{i}"), &format!("{i}"))],
                        &[],
                        &format!("agent {i}"),
                    );
                    barrier.wait();
                    landed(server.land(&repo(), &work, &main_ref()).unwrap())
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();

        let head = server.get_ref(&repo(), &main_ref()).unwrap().unwrap();
        let final_files = contents(&*server, &head);
        assert_eq!(
            final_files.len(),
            9,
            "the shared file and every agent's file"
        );
        for i in 0..8 {
            assert!(final_files.contains(&(format!("agent-{i}"), format!("{i}"))));
        }
        // Every landing is in main's history, one after another.
        for (tip, ..) in &results {
            assert!(server.is_ancestor(&repo(), tip, &head).unwrap());
        }
        // The ref's history is a single chain of fast-forwards.
        let log = server.meta().ref_updates(&repo(), 0, 100).unwrap();
        assert_eq!(log.len(), 9);
        for pair in log.windows(2) {
            assert_eq!(pair[1].old, pair[0].new);
        }
    }

    #[test]
    fn of_many_conflicting_landings_exactly_one_wins() {
        let server = Arc::new(InMemoryServer::in_memory());
        let base = make(&*server, &[], &[("hot", "0")], &[], "base");
        server.land(&repo(), &base, &main_ref()).unwrap();

        let barrier = Arc::new(Barrier::new(6));
        let handles: Vec<_> = (0..6)
            .map(|i| {
                let (server, barrier) = (Arc::clone(&server), Arc::clone(&barrier));
                thread::spawn(move || {
                    let work = make(
                        &*server,
                        &[base],
                        &[("hot", &format!("edit {i}"))],
                        &[],
                        &format!("edit {i}"),
                    );
                    barrier.wait();
                    server.land(&repo(), &work, &main_ref()).unwrap()
                })
            })
            .collect();
        let outcomes: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();

        let wins = outcomes
            .iter()
            .filter(|o| matches!(o, LandOutcome::Landed { .. }))
            .count();
        let conflicts = outcomes
            .iter()
            .filter(|o| matches!(o, LandOutcome::Conflicts { .. }))
            .count();
        assert_eq!((wins, conflicts), (1, 5), "{outcomes:?}");
        let head = server.get_ref(&repo(), &main_ref()).unwrap().unwrap();
        let files = contents(&*server, &head);
        assert!(files[0].1.starts_with("edit "));
    }

    #[test]
    fn the_target_ref_keeps_only_fast_forward_history() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("f", "0")], &[], "base");
        server.land(&repo(), &base, &main_ref()).unwrap();
        for i in 0..5 {
            let work = make(
                &server,
                &[base],
                &[(&format!("f{i}"), "x")],
                &[],
                &format!("w{i}"),
            );
            server.land(&repo(), &work, &main_ref()).unwrap();
        }
        // Every update to main descended from the one before it.
        let log = server.meta().ref_updates(&repo(), 0, 100).unwrap();
        for pair in log.windows(2) {
            assert!(
                server
                    .is_ancestor(&repo(), &pair[0].new.unwrap(), &pair[1].new.unwrap())
                    .unwrap()
            );
        }
        let head = server.get_ref(&repo(), &main_ref()).unwrap().unwrap();
        assert_eq!(
            RefStore::list(server.meta(), &repo()).unwrap(),
            [(main_ref(), head)]
        );
        // The base, five works, and a rebased copy of each work but the first,
        // which fast-forwarded. The unused originals stay in the log.
        let count = ChangesetLog::scan(server.meta(), &repo(), 0, 1000)
            .unwrap()
            .len();
        assert_eq!(count, 1 + 5 + 4);
    }
}
