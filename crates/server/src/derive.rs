//! The derived-data framework (task 4.1, ADR 0023).
//!
//! Derived data is everything computed from changesets rather than stored in
//! them: ancestry accelerators, path history, blame. Each type is defined
//! recursively: the value for a changeset is a function of the changeset and
//! the values for its parents. So computing one value computes whatever its
//! ancestors are missing, oldest first, and writes each back so it is computed
//! once.
//!
//! A type has a kind name and a version. Changing how it is computed means a
//! new version, whose values live beside the old ones while it is filled in.
//! Types can be computed lazily, on first read, or eagerly, as each changeset
//! is created. Eager computation is an optimisation only: a failure to
//! compute or write is logged and the value is computed lazily later, so it
//! can never make creating a changeset fail.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use graftwood_core::encoding::DecodeError;
use graftwood_core::{Changeset, ChangesetId, RepoId};
use graftwood_store::{BlobStore, DerivedStore, MetaStore};

use crate::{Server, ServerError};

/// A kind of derived data.
pub trait DerivedType: 'static {
    /// What is derived for one changeset.
    type Value: Send + Sync + 'static;

    /// The name values are stored under (see `validate_derived_kind`).
    const KIND: &'static str;

    /// Bump this whenever the computation or the encoding changes.
    const VERSION: u32;

    fn encode(value: &Self::Value) -> Vec<u8>;

    fn decode(bytes: &[u8]) -> Result<Self::Value, DecodeError>;

    /// The value for `id`, given the values of its parents in order. May read
    /// anything else from the server, such as trees or the values of other
    /// ancestors, which are guaranteed to be computable.
    fn compute<B: BlobStore, M: MetaStore>(
        server: &Server<B, M>,
        repo: &RepoId,
        id: &ChangesetId,
        changeset: &Changeset,
        parents: &[Arc<Self::Value>],
    ) -> Result<Self::Value, ServerError>;
}

/// What an eager hook is: a function that derives one type for one changeset.
pub(crate) type EagerHook<B, M> =
    fn(&Server<B, M>, &RepoId, &ChangesetId) -> Result<(), ServerError>;

fn eager_one<T: DerivedType, B: BlobStore, M: MetaStore>(
    server: &Server<B, M>,
    repo: &RepoId,
    id: &ChangesetId,
) -> Result<(), ServerError> {
    server.derived::<T>(repo, id).map(|_| ())
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// Compute type `T` for every changeset as it is created.
    pub fn with_eager<T: DerivedType>(mut self) -> Self {
        self.eager.push(eager_one::<T, B, M>);
        self
    }

    pub(crate) fn derive_eager(&self, repo: &RepoId, id: &ChangesetId) {
        for hook in &self.eager {
            if let Err(err) = hook(self, repo, id) {
                // The changeset is safely stored. The value will be computed
                // when something asks for it.
                tracing::warn!(%repo, %id, "eager derivation failed: {err}");
            }
        }
    }

    /// The stored value of `T` for `id`, if there is a usable one. Bytes that
    /// no longer decode are treated as absent so they are recomputed.
    pub(crate) fn derived_stored<T: DerivedType>(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<Option<Arc<T::Value>>, ServerError> {
        match DerivedStore::get(self.meta(), repo, T::KIND, T::VERSION, id)? {
            None => Ok(None),
            Some(bytes) => match T::decode(&bytes) {
                Ok(value) => Ok(Some(Arc::new(value))),
                Err(err) => {
                    tracing::warn!(%repo, %id, kind = T::KIND, "stored derived value is unreadable, recomputing: {err}");
                    Ok(None)
                }
            },
        }
    }

    pub(crate) fn derived_store<T: DerivedType>(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
        value: &T::Value,
    ) -> Result<(), ServerError> {
        DerivedStore::put(
            self.meta(),
            repo,
            T::KIND,
            T::VERSION,
            id,
            &T::encode(value),
        )?;
        Ok(())
    }

    /// The value of `T` for `id`, computing and storing it, and the values of
    /// any ancestors that lack one, if necessary.
    ///
    /// The walk is iterative, so the depth of history is limited only by
    /// `Limits::max_derive_steps`, the most changesets one call computes. A
    /// call over that limit fails having stored what it computed, so calling
    /// again continues from there.
    pub fn derived<T: DerivedType>(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<Arc<T::Value>, ServerError> {
        self.derive_with::<T>(repo, id, false)
    }

    /// Like [`derived`](Self::derived) but computes `id` itself again even if
    /// a value is stored, replacing it. Ancestors' stored values are trusted.
    /// This is what recomputing after a bug fix uses (task 4.2).
    pub fn rederive<T: DerivedType>(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<Arc<T::Value>, ServerError> {
        self.derive_with::<T>(repo, id, true)
    }

    fn derive_with<T: DerivedType>(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
        force_root: bool,
    ) -> Result<Arc<T::Value>, ServerError> {
        let budget = self.limits().max_derive_steps.max(1);
        let mut values: HashMap<ChangesetId, Arc<T::Value>> = HashMap::new();
        let mut visiting: HashSet<ChangesetId> = HashSet::new();
        // `true` marks a changeset whose parents have been handled.
        let mut stack: Vec<(ChangesetId, bool)> = vec![(*id, false)];
        let mut computed = 0usize;

        while let Some((current, parents_done)) = stack.pop() {
            if !parents_done {
                if values.contains_key(&current) || !visiting.insert(current) {
                    continue;
                }
                if !(force_root && current == *id)
                    && let Some(value) = self.derived_stored::<T>(repo, &current)?
                {
                    values.insert(current, value);
                    continue;
                }
                let parents = self.parents_of(repo, &current)?;
                stack.push((current, true));
                for parent in parents.into_iter().rev() {
                    stack.push((parent, false));
                }
            } else {
                if computed >= budget {
                    return Err(ServerError::TooMany {
                        what: "changesets to derive in one request",
                        limit: budget,
                        got: budget + 1,
                    });
                }
                computed += 1;
                let changeset = self.changeset(repo, &current)?;
                let parent_values: Vec<Arc<T::Value>> = changeset
                    .parents()
                    .iter()
                    .map(|p| Arc::clone(&values[p]))
                    .collect();
                let value = Arc::new(T::compute(
                    self,
                    repo,
                    &current,
                    &changeset,
                    &parent_values,
                )?);
                self.derived_store::<T>(repo, &current, &value)?;
                values.insert(current, value);
            }
        }
        Ok(Arc::clone(&values[id]))
    }
}

/// The derived-data types a deployment can backfill, by kind name.
pub const KINDS: &[&str] = &["skip-list", "path-index", "blame", "copies"];

/// What a maintenance run does to each changeset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Maintenance {
    /// Compute what is missing.
    Backfill,
    /// Check stored values against a fresh computation, changing nothing.
    Verify,
    /// Compute everything again, replacing what is stored.
    Recompute,
}

/// One batch of maintenance, in terms any kind can report.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MaintenanceStep {
    pub progress: crate::backfill::BackfillProgress,
    /// For verification: changesets with no value, and with a wrong one.
    pub missing: usize,
    pub mismatched: usize,
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// Run one batch of `what` for the derived type named `kind`, resuming
    /// after log position `after_seq`. `None` if the kind is not known.
    pub fn maintain(
        &self,
        kind: &str,
        what: Maintenance,
        repo: &RepoId,
        after_seq: u64,
        batch: usize,
    ) -> Option<Result<MaintenanceStep, ServerError>> {
        fn step<T: DerivedType, B: BlobStore, M: MetaStore>(
            server: &Server<B, M>,
            what: Maintenance,
            repo: &RepoId,
            after_seq: u64,
            batch: usize,
        ) -> Result<MaintenanceStep, ServerError> {
            Ok(match what {
                Maintenance::Backfill => MaintenanceStep {
                    progress: server.backfill::<T>(repo, after_seq, batch)?,
                    missing: 0,
                    mismatched: 0,
                },
                Maintenance::Recompute => MaintenanceStep {
                    progress: server.recompute::<T>(repo, after_seq, batch)?,
                    missing: 0,
                    mismatched: 0,
                },
                Maintenance::Verify => {
                    let report = server.verify::<T>(repo, after_seq, batch)?;
                    MaintenanceStep {
                        progress: report.progress,
                        missing: report.missing.len(),
                        mismatched: report.mismatched.len(),
                    }
                }
            })
        }
        use crate::blame::Blame;
        use crate::copies::Copies;
        use crate::path_history::PathIndex;
        use crate::skiplist::Skips;
        Some(match kind {
            "skip-list" => step::<Skips, B, M>(self, what, repo, after_seq, batch),
            "path-index" => step::<PathIndex, B, M>(self, what, repo, after_seq, batch),
            "blame" => step::<Blame, B, M>(self, what, repo, after_seq, batch),
            "copies" => step::<Copies, B, M>(self, what, repo, after_seq, batch),
            _ => return None,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::atomic::Ordering;

    use graftwood_core::encoding::{Reader, Writer};
    use proptest::prelude::*;

    use super::*;
    use crate::InMemoryServer;
    use crate::testutil::*;

    /// A simple type: the depth of a changeset (the length of its longest
    /// chain of ancestors). Counts how often it is computed.
    pub struct Depth;

    thread_local! {
        /// Computations on this thread, so concurrent tests do not disturb
        /// each other's counts.
        pub static COMPUTED: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    impl DerivedType for Depth {
        type Value = u64;
        const KIND: &'static str = "test-depth";
        const VERSION: u32 = 1;

        fn encode(value: &u64) -> Vec<u8> {
            let mut w = Writer::default();
            w.varint(*value);
            w.finish()
        }

        fn decode(bytes: &[u8]) -> Result<u64, DecodeError> {
            let mut r = Reader::new(bytes);
            let v = r.varint()?;
            r.finish()?;
            Ok(v)
        }

        fn compute<B: BlobStore, M: MetaStore>(
            _: &Server<B, M>,
            _: &RepoId,
            _: &ChangesetId,
            _: &Changeset,
            parents: &[Arc<u64>],
        ) -> Result<u64, ServerError> {
            COMPUTED.with(|c| c.set(c.get() + 1));
            Ok(parents.iter().map(|p| **p).max().map_or(0, |m| m + 1))
        }
    }

    /// The same computation under a different version.
    struct DepthV2;
    impl DerivedType for DepthV2 {
        type Value = u64;
        const KIND: &'static str = "test-depth";
        const VERSION: u32 = 2;
        fn encode(value: &u64) -> Vec<u8> {
            Depth::encode(value)
        }
        fn decode(bytes: &[u8]) -> Result<u64, DecodeError> {
            Depth::decode(bytes)
        }
        fn compute<B: BlobStore, M: MetaStore>(
            _: &Server<B, M>,
            _: &RepoId,
            _: &ChangesetId,
            _: &Changeset,
            p: &[Arc<u64>],
        ) -> Result<u64, ServerError> {
            // Depth counted from 1000.
            Ok(p.iter().map(|v| **v).max().map_or(1000, |m| m + 1))
        }
    }

    fn counted<R>(f: impl FnOnce() -> R) -> (R, usize) {
        let before = COMPUTED.with(|c| c.get());
        let out = f();
        (out, COMPUTED.with(|c| c.get()) - before)
    }

    fn chain(server: &InMemoryServer, length: usize) -> Vec<ChangesetId> {
        let mut ids: Vec<ChangesetId> = Vec::new();
        for i in 0..length {
            let parents: Vec<ChangesetId> = ids.last().copied().into_iter().collect();
            ids.push(commit_raw(
                server,
                &parents,
                vec![file("f", &i.to_string())],
                &format!("c{i}"),
            ));
        }
        ids
    }

    #[test]
    fn the_registry_names_every_real_type_and_runs_each_of_them() {
        use crate::blame::Blame;
        use crate::copies::Copies;
        use crate::path_history::PathIndex;
        use crate::skiplist::Skips;
        let names = [Skips::KIND, PathIndex::KIND, Blame::KIND, Copies::KIND];
        assert_eq!(KINDS, names);

        let server = InMemoryServer::in_memory();
        make(&server, &[], &[("f", "a\n")], &[], "c0");
        for kind in KINDS {
            for what in [
                Maintenance::Backfill,
                Maintenance::Verify,
                Maintenance::Recompute,
            ] {
                let step = server
                    .maintain(kind, what, &repo(), 0, 10)
                    .expect("known kind")
                    .unwrap();
                assert_eq!(step.progress.checked, 1, "{kind} {what:?}");
                assert_eq!((step.missing, step.mismatched), (0, 0));
            }
        }
        assert!(
            server
                .maintain("nonsense", Maintenance::Backfill, &repo(), 0, 10)
                .is_none()
        );
    }

    #[test]
    fn a_value_is_computed_from_its_parents_and_only_once() {
        let server = InMemoryServer::in_memory();
        let ids = chain(&server, 6);
        let ((first, n), _) = (
            counted(|| *server.derived::<Depth>(&repo(), &ids[5]).unwrap()),
            (),
        );
        assert_eq!(first, 5);
        assert_eq!(n, 6, "every ancestor was computed");

        let (again, n) = counted(|| *server.derived::<Depth>(&repo(), &ids[5]).unwrap());
        assert_eq!(
            (again, n),
            (5, 0),
            "the stored value is read, not recomputed"
        );
        let (middle, n) = counted(|| *server.derived::<Depth>(&repo(), &ids[2]).unwrap());
        assert_eq!((middle, n), (2, 0), "ancestors were written back too");
    }

    #[test]
    fn a_stored_value_stops_the_walk() {
        let server = InMemoryServer::in_memory();
        let ids = chain(&server, 10);
        counted(|| server.derived::<Depth>(&repo(), &ids[4]).unwrap());
        let (value, n) = counted(|| *server.derived::<Depth>(&repo(), &ids[9]).unwrap());
        assert_eq!(
            (value, n),
            (9, 5),
            "only the missing newer part is computed"
        );
    }

    #[test]
    fn histories_with_merges_use_every_parent() {
        let server = InMemoryServer::in_memory();
        let a = commit_raw(&server, &[], vec![file("a", "1")], "a");
        let b = commit_raw(&server, &[a], vec![file("b", "1")], "b");
        let c = commit_raw(&server, &[b], vec![file("c", "1")], "c");
        let d = commit_raw(&server, &[a], vec![file("d", "1")], "d");
        let m = commit_raw(&server, &[d, c], vec![file("m", "1")], "m");
        assert_eq!(*server.derived::<Depth>(&repo(), &m).unwrap(), 3);
    }

    #[test]
    fn a_very_long_history_does_not_overflow_the_stack() {
        let server = InMemoryServer::in_memory().with_limits(crate::Limits {
            max_derive_steps: usize::MAX,
            ..crate::Limits::default()
        });
        let ids = chain(&server, 30_000);
        assert_eq!(
            *server
                .derived::<Depth>(&repo(), ids.last().unwrap())
                .unwrap(),
            29_999
        );
    }

    #[test]
    fn a_request_over_the_step_limit_fails_but_keeps_its_progress() {
        let server = InMemoryServer::in_memory().with_limits(crate::Limits {
            max_derive_steps: 4,
            ..crate::Limits::default()
        });
        let ids = chain(&server, 10);
        let tip = ids.last().unwrap();
        // Each call computes up to four more changesets, oldest first.
        let mut calls = 0;
        let value = loop {
            calls += 1;
            match server.derived::<Depth>(&repo(), tip) {
                Ok(v) => break *v,
                Err(ServerError::TooMany { .. }) => assert!(calls < 10, "no progress"),
                Err(other) => panic!("{other}"),
            }
        };
        assert_eq!(value, 9);
        assert_eq!(calls, 3);
    }

    #[test]
    fn unreadable_stored_bytes_are_recomputed_and_replaced() {
        let server = InMemoryServer::in_memory();
        let ids = chain(&server, 3);
        server.derived::<Depth>(&repo(), &ids[2]).unwrap();
        DerivedStore::put(
            server.meta(),
            &repo(),
            Depth::KIND,
            Depth::VERSION,
            &ids[2],
            b"\xff\xff garbage",
        )
        .unwrap();
        assert_eq!(*server.derived::<Depth>(&repo(), &ids[2]).unwrap(), 2);
        let healed =
            DerivedStore::get(server.meta(), &repo(), Depth::KIND, Depth::VERSION, &ids[2])
                .unwrap()
                .unwrap();
        assert_eq!(Depth::decode(&healed).unwrap(), 2);
    }

    #[test]
    fn rederive_replaces_a_stored_value() {
        let server = InMemoryServer::in_memory();
        let ids = chain(&server, 3);
        server.derived::<Depth>(&repo(), &ids[2]).unwrap();
        DerivedStore::put(
            server.meta(),
            &repo(),
            Depth::KIND,
            Depth::VERSION,
            &ids[2],
            &Depth::encode(&77),
        )
        .unwrap();
        assert_eq!(*server.derived::<Depth>(&repo(), &ids[2]).unwrap(), 77);
        assert_eq!(*server.rederive::<Depth>(&repo(), &ids[2]).unwrap(), 2);
        assert_eq!(*server.derived::<Depth>(&repo(), &ids[2]).unwrap(), 2);
    }

    #[test]
    fn versions_do_not_see_each_other() {
        let server = InMemoryServer::in_memory();
        let ids = chain(&server, 3);
        assert_eq!(*server.derived::<Depth>(&repo(), &ids[2]).unwrap(), 2);
        assert_eq!(*server.derived::<DepthV2>(&repo(), &ids[2]).unwrap(), 1002);
        assert_eq!(*server.derived::<Depth>(&repo(), &ids[2]).unwrap(), 2);
    }

    #[test]
    fn unknown_changesets_are_errors() {
        let server = InMemoryServer::in_memory();
        let ghost = ChangesetId::from_bytes([5; 32]);
        assert!(matches!(
            server.derived::<Depth>(&repo(), &ghost),
            Err(ServerError::MissingChangeset(id)) if id == ghost
        ));
    }

    #[test]
    fn eager_types_are_ready_as_soon_as_a_changeset_exists() {
        let server = InMemoryServer::in_memory().with_eager::<Depth>();
        let a = make(&server, &[], &[("a", "1")], &[], "a");
        let b = make(&server, &[a], &[("b", "1")], &[], "b");
        for (id, depth) in [(a, 0), (b, 1)] {
            let stored =
                DerivedStore::get(server.meta(), &repo(), Depth::KIND, Depth::VERSION, &id)
                    .unwrap()
                    .unwrap();
            assert_eq!(Depth::decode(&stored).unwrap(), depth);
        }
    }

    #[test]
    fn a_failing_eager_derivation_never_fails_creation() {
        let server = faulty_server().with_eager::<Depth>();
        server.meta().fail_derived_put.store(1, Ordering::SeqCst);
        let a = make(&server, &[], &[("a", "1")], &[], "a");
        assert!(
            DerivedStore::get(server.meta(), &repo(), Depth::KIND, Depth::VERSION, &a)
                .unwrap()
                .is_none(),
            "the write failed"
        );
        // It is computed lazily instead.
        assert_eq!(*server.derived::<Depth>(&repo(), &a).unwrap(), 0);
        // Re-sending the same changeset does not run hooks again, so nothing
        // is derived twice for a retry.
    }

    fn dag() -> impl Strategy<Value = Vec<Vec<usize>>> {
        prop::collection::vec(
            prop::collection::vec(any::<prop::sample::Index>(), 0..3),
            1..25,
        )
        .prop_map(|raw| {
            raw.into_iter()
                .enumerate()
                .map(|(i, picks)| {
                    let mut parents: Vec<usize> = if i == 0 {
                        vec![]
                    } else {
                        picks.iter().map(|p| p.index(i)).collect()
                    };
                    parents.sort();
                    parents.dedup();
                    parents
                })
                .collect()
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn derived_depth_matches_a_naive_computation_in_any_order(
            spec in dag(),
            order in prop::collection::vec(any::<prop::sample::Index>(), 1..10),
        ) {
            let server = InMemoryServer::in_memory();
            let mut ids: Vec<ChangesetId> = Vec::new();
            let mut naive: Vec<u64> = Vec::new();
            for (i, parents) in spec.iter().enumerate() {
                let parent_ids: Vec<ChangesetId> = parents.iter().map(|p| ids[*p]).collect();
                ids.push(commit_raw(&server, &parent_ids, vec![file("f", &i.to_string())], &format!("n{i}")));
                naive.push(parents.iter().map(|p| naive[*p] + 1).max().unwrap_or(0));
            }
            // Ask in an arbitrary order, so stored and missing parts mix.
            for pick in order {
                let i = pick.index(ids.len());
                prop_assert_eq!(*server.derived::<Depth>(&repo(), &ids[i]).unwrap(), naive[i]);
            }
        }
    }
}
