//! Rebasing changesets onto a new base (task 3.15).
//!
//! Rebasing replays a changeset's work on top of a different changeset. The
//! work is what the changeset changed relative to its own parent. It is
//! combined with the state of the new base by a three-way merge of trees
//! (ADR 0017): base is the changeset's parent, ours is the new base, theirs is
//! the changeset. The result is a new changeset whose only parent is the new
//! base, with the original's author, message and timestamp, so rebasing is
//! deterministic and repeating it returns the same changeset (ADR 0016). The
//! original is never modified.
//!
//! Only changesets with exactly one parent can be rebased: a root has no work
//! to replay, and a merge has no single base to replay against.

use graftwood_core::{ChangesetId, RepoId};
use graftwood_store::{BlobStore, MetaStore};

use crate::merge::{Conflict, TreeMerge};
use crate::{CreatedChangeset, NewChangeset, Server, ServerError};

/// What rebasing one changeset did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RebaseOutcome {
    /// The changeset already sits directly on the new base.
    AlreadyBased,
    /// Its work is already in the new base, either because the changeset is
    /// part of the new base's history or because the new base's files already
    /// show every one of its changes. There is nothing left to replay.
    AlreadyApplied,
    /// The rebased changeset, recorded.
    Rebased(CreatedChangeset),
    /// The work cannot be combined with the new base. Nothing was stored.
    Conflicts(Vec<Conflict>),
}

/// What rebasing a chain of changesets did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StackRebase {
    /// The tip is already part of the new base's history.
    AlreadyIncluded,
    /// Every changeset's work was already in the new base.
    NothingToApply,
    /// The chain now sits on the new base, ending at `tip`. `rebased` is how
    /// many of its changesets had to be recreated (zero when it already sat
    /// there).
    Rebased { tip: ChangesetId, rebased: usize },
    /// A changeset in the chain conflicts with the new base. The changesets
    /// below it were already rebased and remain in the log as unreferenced
    /// work, which is harmless.
    Conflicts {
        at: ChangesetId,
        conflicts: Vec<Conflict>,
    },
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// Replay changeset `id` on top of `onto`.
    pub fn rebase(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
        onto: &ChangesetId,
    ) -> Result<RebaseOutcome, ServerError> {
        let changeset = self.changeset(repo, id)?;
        self.generation_of(repo, onto)?; // the new base must exist

        // A changeset whose first parent is already the new base has nothing to
        // replay, whether or not it is a merge. A merge changeset can sit on
        // the target like this, for example one made by merging two branches
        // that both grew from the current head.
        if changeset.first_parent() == Some(onto) {
            return Ok(RebaseOutcome::AlreadyBased);
        }

        let base = match changeset.parents() {
            [] => {
                return Err(ServerError::CannotRebase {
                    id: *id,
                    reason: "it is a root changeset, so it has no base to replay against",
                });
            }
            [only] => *only,
            _ => {
                return Err(ServerError::CannotRebase {
                    id: *id,
                    reason: "it is a merge, which has no single base",
                });
            }
        };
        if self.is_ancestor(repo, id, onto)? {
            return Ok(RebaseOutcome::AlreadyApplied);
        }

        let base_tree = self.tree_at(repo, &base)?;
        let onto_tree = self.tree_at(repo, onto)?;
        let own_tree = self.tree_at(repo, id)?;
        let merged =
            match self.merge_trees(repo, Some(base_tree), Some(onto_tree), Some(own_tree))? {
                TreeMerge::Clean(tree) => tree,
                TreeMerge::Conflicts(conflicts) => return Ok(RebaseOutcome::Conflicts(conflicts)),
            };
        if merged == onto_tree {
            return Ok(RebaseOutcome::AlreadyApplied);
        }

        let changes = self.changes_between(repo, Some(onto_tree), Some(merged))?;
        let created = self.create_changeset(
            repo,
            NewChangeset {
                parents: vec![*onto],
                changes,
                author: changeset.author().to_owned(),
                message: changeset.message().to_owned(),
                timestamp_secs: changeset.timestamp_secs(),
            },
        )?;
        Ok(RebaseOutcome::Rebased(created))
    }

    /// Replay the chain of changesets that ends at `tip` on top of `onto`.
    ///
    /// The chain is what is left of `tip`'s first-parent history after
    /// removing everything that is already part of `onto`'s history. Each
    /// changeset is replayed in order on top of the previous one's
    /// replacement. Changesets of the chain that were merges or roots cannot be
    /// replayed.
    pub fn rebase_stack(
        &self,
        repo: &RepoId,
        tip: &ChangesetId,
        onto: &ChangesetId,
    ) -> Result<StackRebase, ServerError> {
        self.generation_of(repo, onto)?;

        // Walk down from the tip until reaching history `onto` already has.
        let mut chain = Vec::new();
        let mut cursor = *tip;
        while !self.is_ancestor(repo, &cursor, onto)? {
            let changeset = self.changeset(repo, &cursor)?;
            chain.push(cursor);
            match changeset.first_parent() {
                Some(parent) => cursor = *parent,
                None => break,
            }
        }
        if chain.is_empty() {
            return Ok(StackRebase::AlreadyIncluded);
        }

        let mut current = *onto;
        let mut rebased = 0;
        for id in chain.into_iter().rev() {
            match self.rebase(repo, &id, &current)? {
                RebaseOutcome::AlreadyBased => current = id,
                RebaseOutcome::AlreadyApplied => {}
                RebaseOutcome::Rebased(created) => {
                    current = created.id;
                    rebased += 1;
                }
                RebaseOutcome::Conflicts(conflicts) => {
                    return Ok(StackRebase::Conflicts { at: id, conflicts });
                }
            }
        }
        if current == *onto {
            return Ok(StackRebase::NothingToApply);
        }
        Ok(StackRebase::Rebased {
            tip: current,
            rebased,
        })
    }
}

#[cfg(test)]
mod tests {
    use graftwood_store::ChangesetLog;

    use super::*;
    use crate::InMemoryServer;
    use crate::merge::ConflictKind;
    use crate::testutil::*;

    fn pairs(list: &[(&str, &str)]) -> Vec<(String, String)> {
        list.iter()
            .map(|(a, b)| (a.to_string(), b.to_string()))
            .collect()
    }

    fn log_len(server: &InMemoryServer) -> usize {
        server.meta().scan(&repo(), 0, 1000).unwrap().len()
    }

    fn rebased(outcome: RebaseOutcome) -> CreatedChangeset {
        match outcome {
            RebaseOutcome::Rebased(created) => created,
            other => panic!("expected a rebase, got {other:?}"),
        }
    }

    #[test]
    fn a_changeset_is_replayed_on_a_moved_base() {
        let server = InMemoryServer::in_memory();
        let fork = make(&server, &[], &[("shared", "s")], &[], "fork");
        let main = make(&server, &[fork], &[("from-main", "m")], &[], "main moved");
        let work = make(&server, &[fork], &[("from-work", "w")], &[], "the work");

        let new = rebased(server.rebase(&repo(), &work, &main).unwrap());
        assert!(new.is_new);
        assert_ne!(new.id, work);

        let stored = server.find_changeset(&repo(), &new.id).unwrap().unwrap();
        assert_eq!(stored.parents(), [main]);
        assert_eq!(
            stored.changes().len(),
            1,
            "just the work, not what main did"
        );
        assert_eq!(
            contents(&server, &new.id),
            pairs(&[("from-main", "m"), ("from-work", "w"), ("shared", "s")])
        );
        // Authorship and time survive, and the original is untouched.
        let original = server.find_changeset(&repo(), &work).unwrap().unwrap();
        assert_eq!(
            (stored.author(), stored.message(), stored.timestamp_secs()),
            (
                original.author(),
                original.message(),
                original.timestamp_secs()
            )
        );
        assert_eq!(original.parents(), [fork]);
        assert_eq!(
            contents(&server, &work),
            pairs(&[("from-work", "w"), ("shared", "s")])
        );
    }

    #[test]
    fn edits_and_deletions_are_replayed_too() {
        let server = InMemoryServer::in_memory();
        let fork = make(
            &server,
            &[],
            &[("a", "1"), ("b", "1"), ("c", "1")],
            &[],
            "fork",
        );
        let main = make(&server, &[fork], &[("c", "main edit")], &[], "main");
        let work = make(&server, &[fork], &[("a", "work edit")], &["b"], "work");
        let new = rebased(server.rebase(&repo(), &work, &main).unwrap());
        assert_eq!(
            contents(&server, &new.id),
            pairs(&[("a", "work edit"), ("c", "main edit")])
        );
    }

    #[test]
    fn rebasing_twice_returns_the_same_changeset() {
        let server = InMemoryServer::in_memory();
        let fork = make(&server, &[], &[("s", "s")], &[], "fork");
        let main = make(&server, &[fork], &[("m", "m")], &[], "main");
        let work = make(&server, &[fork], &[("w", "w")], &[], "work");
        let first = rebased(server.rebase(&repo(), &work, &main).unwrap());
        let again = rebased(server.rebase(&repo(), &work, &main).unwrap());
        assert!(first.is_new && !again.is_new);
        assert_eq!((first.id, first.seq), (again.id, again.seq));
    }

    #[test]
    fn a_changeset_already_on_the_base_is_left_alone() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("f", "1")], &[], "base");
        let work = make(&server, &[base], &[("g", "2")], &[], "work");
        assert_eq!(
            server.rebase(&repo(), &work, &base).unwrap(),
            RebaseOutcome::AlreadyBased
        );
    }

    #[test]
    fn work_already_in_the_base_has_nothing_to_replay() {
        let server = InMemoryServer::in_memory();
        let fork = make(&server, &[], &[("f", "1")], &[], "fork");
        let work = make(&server, &[fork], &[("f", "2")], &[], "work");
        // Part of the base's history.
        let later = make(&server, &[work], &[("x", "x")], &[], "later");
        assert_eq!(
            server.rebase(&repo(), &work, &later).unwrap(),
            RebaseOutcome::AlreadyApplied
        );

        // Not in its history, but the base already has identical files.
        let main = make(
            &server,
            &[fork],
            &[("f", "2")],
            &[],
            "independent same edit",
        );
        assert_eq!(
            server.rebase(&repo(), &work, &main).unwrap(),
            RebaseOutcome::AlreadyApplied
        );
    }

    #[test]
    fn conflicts_are_reported_and_nothing_is_stored() {
        let server = InMemoryServer::in_memory();
        let fork = make(&server, &[], &[("f", "1")], &[], "fork");
        let main = make(&server, &[fork], &[("f", "main")], &[], "main");
        let work = make(&server, &[fork], &[("f", "work")], &[], "work");
        let before = log_len(&server);
        let RebaseOutcome::Conflicts(conflicts) = server.rebase(&repo(), &work, &main).unwrap()
        else {
            panic!("expected conflicts");
        };
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].kind(), ConflictKind::ModifyModify);
        assert_eq!(log_len(&server), before);

        // Deleting what the base edited is a conflict too.
        let deleter = make(&server, &[fork], &[], &["f"], "deleter");
        assert!(matches!(
            server.rebase(&repo(), &deleter, &main).unwrap(),
            RebaseOutcome::Conflicts(c) if c[0].kind() == ConflictKind::DeleteModify
        ));
    }

    #[test]
    fn roots_and_merges_cannot_be_rebased() {
        let server = InMemoryServer::in_memory();
        let a = make(&server, &[], &[("a", "1")], &[], "a");
        let b = make(&server, &[], &[("b", "2")], &[], "b");
        let merge = make(&server, &[a, b], &[], &[], "merge");
        assert!(matches!(
            server.rebase(&repo(), &a, &b),
            Err(ServerError::CannotRebase { .. })
        ));
        // Its second parent is not its base, so it cannot be replayed there.
        assert!(matches!(
            server.rebase(&repo(), &merge, &b),
            Err(ServerError::CannotRebase { .. })
        ));
    }

    #[test]
    fn a_merge_that_already_sits_on_the_base_is_left_alone() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("s", "s")], &[], "base");
        let a = make(&server, &[base], &[("a", "1")], &[], "a");
        let b = make(&server, &[base], &[("b", "2")], &[], "b");
        let merge = make(&server, &[a, b], &[("b", "2")], &[], "merge");

        // Its first parent is `a`, so it is already based on `a`.
        assert_eq!(
            server.rebase(&repo(), &merge, &a).unwrap(),
            RebaseOutcome::AlreadyBased
        );
        // A stack ending in the merge, sitting on `base`, needs nothing done.
        assert_eq!(
            server.rebase_stack(&repo(), &merge, &base).unwrap(),
            StackRebase::Rebased {
                tip: merge,
                rebased: 0
            }
        );
    }

    #[test]
    fn a_merge_in_a_stack_that_has_to_move_still_cannot_be_replayed() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("s", "s")], &[], "base");
        let a = make(&server, &[base], &[("a", "1")], &[], "a");
        let b = make(&server, &[base], &[("b", "2")], &[], "b");
        let merge = make(&server, &[a, b], &[("b", "2")], &[], "merge");
        let moved = make(&server, &[base], &[("m", "m")], &[], "main moved");
        // The stack has to be recreated on `moved`, and a merge has no single
        // base to replay against, so the request is refused, not guessed at.
        assert!(matches!(
            server.rebase_stack(&repo(), &merge, &moved),
            Err(ServerError::CannotRebase { .. })
        ));
    }

    #[test]
    fn a_changeset_can_be_replayed_onto_an_unrelated_base() {
        let server = InMemoryServer::in_memory();
        let fork = make(&server, &[], &[("a", "1")], &[], "fork");
        let work = make(&server, &[fork], &[("b", "2")], &[], "work");
        let elsewhere = make(&server, &[], &[("z", "9")], &[], "elsewhere");
        let new = rebased(server.rebase(&repo(), &work, &elsewhere).unwrap());
        // Like a cherry-pick: only the work comes across, not the old parent's files.
        assert_eq!(contents(&server, &new.id), pairs(&[("b", "2"), ("z", "9")]));
    }

    #[test]
    fn a_stack_is_replayed_in_order() {
        let server = InMemoryServer::in_memory();
        let fork = make(&server, &[], &[("shared", "s")], &[], "fork");
        let m1 = make(&server, &[fork], &[("m1", "1")], &[], "m1");
        let m2 = make(&server, &[m1], &[("m2", "2")], &[], "m2");
        let c1 = make(&server, &[fork], &[("a", "a1")], &[], "c1");
        let c2 = make(&server, &[c1], &[("b", "b1")], &[], "c2");
        let c3 = make(&server, &[c2], &[("a", "a2")], &[], "c3");

        let StackRebase::Rebased { tip, rebased } = server.rebase_stack(&repo(), &c3, &m2).unwrap()
        else {
            panic!("expected a rebase");
        };
        assert_eq!(rebased, 3);
        assert_eq!(
            contents(&server, &tip),
            pairs(&[
                ("a", "a2"),
                ("b", "b1"),
                ("m1", "1"),
                ("m2", "2"),
                ("shared", "s")
            ])
        );
        // The new chain sits on m2: three changesets deep.
        let mut depth = 0;
        let mut cursor = tip;
        while cursor != m2 {
            let cs = server.find_changeset(&repo(), &cursor).unwrap().unwrap();
            cursor = cs.parents()[0];
            depth += 1;
        }
        assert_eq!(depth, 3);
        assert!(server.is_ancestor(&repo(), &m2, &tip).unwrap());
    }

    #[test]
    fn only_the_part_of_a_stack_not_already_in_the_base_is_replayed() {
        let server = InMemoryServer::in_memory();
        let fork = make(&server, &[], &[("s", "s")], &[], "fork");
        let c1 = make(&server, &[fork], &[("one", "1")], &[], "c1");
        let c2 = make(&server, &[c1], &[("two", "2")], &[], "c2");
        let c3 = make(&server, &[c2], &[("three", "3")], &[], "c3");
        // main already contains c1.
        let main = make(&server, &[c1], &[("main", "m")], &[], "main");

        let StackRebase::Rebased { tip, rebased } =
            server.rebase_stack(&repo(), &c3, &main).unwrap()
        else {
            panic!("expected a rebase");
        };
        assert_eq!(rebased, 2, "c2 and c3 only");
        assert_eq!(
            contents(&server, &tip),
            pairs(&[
                ("main", "m"),
                ("one", "1"),
                ("s", "s"),
                ("three", "3"),
                ("two", "2")
            ])
        );
    }

    #[test]
    fn a_stack_already_on_the_base_is_unchanged() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("f", "1")], &[], "base");
        let c1 = make(&server, &[base], &[("a", "1")], &[], "c1");
        let c2 = make(&server, &[c1], &[("b", "2")], &[], "c2");
        let before = log_len(&server);
        assert_eq!(
            server.rebase_stack(&repo(), &c2, &base).unwrap(),
            StackRebase::Rebased {
                tip: c2,
                rebased: 0
            }
        );
        assert_eq!(log_len(&server), before);
    }

    #[test]
    fn a_stack_that_is_already_included_is_recognized() {
        let server = InMemoryServer::in_memory();
        let a = make(&server, &[], &[("f", "1")], &[], "a");
        let b = make(&server, &[a], &[("f", "2")], &[], "b");
        assert_eq!(
            server.rebase_stack(&repo(), &a, &b).unwrap(),
            StackRebase::AlreadyIncluded
        );
        assert_eq!(
            server.rebase_stack(&repo(), &b, &b).unwrap(),
            StackRebase::AlreadyIncluded
        );
    }

    #[test]
    fn a_stack_whose_work_is_already_in_the_base_has_nothing_to_apply() {
        let server = InMemoryServer::in_memory();
        let fork = make(&server, &[], &[("f", "1")], &[], "fork");
        let c1 = make(&server, &[fork], &[("f", "2")], &[], "c1");
        let main = make(
            &server,
            &[fork],
            &[("f", "2")],
            &[],
            "same edit made independently",
        );
        assert_eq!(
            server.rebase_stack(&repo(), &c1, &main).unwrap(),
            StackRebase::NothingToApply
        );
    }

    #[test]
    fn a_conflict_partway_through_a_stack_names_the_changeset() {
        let server = InMemoryServer::in_memory();
        let fork = make(&server, &[], &[("f", "1"), ("g", "1")], &[], "fork");
        let main = make(&server, &[fork], &[("g", "main")], &[], "main");
        let c1 = make(&server, &[fork], &[("a", "a")], &[], "c1");
        let c2 = make(&server, &[c1], &[("g", "mine")], &[], "c2");
        let c3 = make(&server, &[c2], &[("b", "b")], &[], "c3");

        match server.rebase_stack(&repo(), &c3, &main).unwrap() {
            StackRebase::Conflicts { at, conflicts } => {
                assert_eq!(at, c2);
                assert_eq!(conflicts[0].path.as_str(), "g");
            }
            other => panic!("expected a conflict, got {other:?}"),
        }
    }

    #[test]
    fn rebasing_a_stack_twice_creates_nothing_new() {
        let server = InMemoryServer::in_memory();
        let fork = make(&server, &[], &[("s", "s")], &[], "fork");
        let main = make(&server, &[fork], &[("m", "m")], &[], "main");
        let c1 = make(&server, &[fork], &[("a", "a")], &[], "c1");
        let c2 = make(&server, &[c1], &[("b", "b")], &[], "c2");
        let first = server.rebase_stack(&repo(), &c2, &main).unwrap();
        let count = log_len(&server);
        assert_eq!(server.rebase_stack(&repo(), &c2, &main).unwrap(), first);
        assert_eq!(log_len(&server), count);
    }
}
