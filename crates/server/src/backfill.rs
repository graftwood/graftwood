//! Filling in, checking and redoing derived data across a repository
//! (task 4.2, ADR 0023).
//!
//! All three walk the changeset log in sequence order. A changeset is always
//! logged after its parents, so by the time one is reached its parents'
//! values are ready and each step is one computation. A walk handles at most a
//! batch at a time and reports where it stopped, so a long job is a loop that
//! can be interrupted and resumed. Running a step again is harmless.

use graftwood_core::{ChangesetId, RepoId};
use graftwood_store::{BlobStore, ChangesetLog, MetaStore};

use crate::derive::DerivedType;
use crate::{Server, ServerError};

/// Where a batch got to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackfillProgress {
    /// Resume from here: the log position of the last entry looked at.
    pub scanned_to: u64,
    /// Changesets looked at in this batch.
    pub checked: usize,
    /// Values computed and stored in this batch (for `verify`, always zero).
    pub computed: usize,
    /// Whether the end of the log was reached.
    pub complete: bool,
}

/// What a verification batch found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VerifyReport {
    pub progress: BackfillProgress,
    /// Changesets with no stored value.
    pub missing: Vec<ChangesetId>,
    /// Changesets whose stored value differs from a fresh computation.
    pub mismatched: Vec<ChangesetId>,
}

impl VerifyReport {
    pub fn is_clean(&self) -> bool {
        self.missing.is_empty() && self.mismatched.is_empty()
    }
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// Compute `T` for up to `batch` changesets after log position
    /// `after_seq`, skipping those that already have a value.
    pub fn backfill<T: DerivedType>(
        &self,
        repo: &RepoId,
        after_seq: u64,
        batch: usize,
    ) -> Result<BackfillProgress, ServerError> {
        self.walk(repo, after_seq, batch, |id| {
            if self.derived_stored::<T>(repo, id)?.is_some() {
                return Ok(0);
            }
            self.derived::<T>(repo, id)?;
            Ok(1)
        })
    }

    /// Compute `T` again for up to `batch` changesets after `after_seq`,
    /// replacing what is stored. Because parents come first, each changeset is
    /// computed from freshly recomputed parents, so a whole repository comes
    /// out right after a bug fix, as long as every batch is run in order.
    pub fn recompute<T: DerivedType>(
        &self,
        repo: &RepoId,
        after_seq: u64,
        batch: usize,
    ) -> Result<BackfillProgress, ServerError> {
        self.walk(repo, after_seq, batch, |id| {
            self.rederive::<T>(repo, id)?;
            Ok(1)
        })
    }

    /// Check stored values of `T` against a fresh computation for up to
    /// `batch` changesets after `after_seq`, changing nothing. Each is
    /// recomputed from its parents' stored values, so a damaged value is
    /// reported along with its direct children, whose stored values were
    /// computed from the good one.
    pub fn verify<T: DerivedType>(
        &self,
        repo: &RepoId,
        after_seq: u64,
        batch: usize,
    ) -> Result<VerifyReport, ServerError> {
        let mut missing = Vec::new();
        let mut mismatched = Vec::new();
        let progress = self.walk(repo, after_seq, batch, |id| {
            let Some(stored) =
                graftwood_store::DerivedStore::get(self.meta(), repo, T::KIND, T::VERSION, id)?
            else {
                missing.push(*id);
                return Ok(0);
            };
            let changeset = self.changeset(repo, id)?;
            let mut parents = Vec::new();
            for parent in changeset.parents() {
                parents.push(self.derived::<T>(repo, parent)?);
            }
            let fresh = T::encode(&T::compute(self, repo, id, &changeset, &parents)?);
            if fresh != stored {
                mismatched.push(*id);
            }
            Ok(0)
        })?;
        Ok(VerifyReport {
            progress,
            missing,
            mismatched,
        })
    }

    fn walk(
        &self,
        repo: &RepoId,
        after_seq: u64,
        batch: usize,
        mut step: impl FnMut(&ChangesetId) -> Result<usize, ServerError>,
    ) -> Result<BackfillProgress, ServerError> {
        let batch = batch.max(1);
        let entries = ChangesetLog::scan(self.meta(), repo, after_seq, batch)?;
        let mut computed = 0;
        for entry in &entries {
            computed += step(&entry.id)?;
        }
        Ok(BackfillProgress {
            scanned_to: entries.last().map_or(after_seq, |e| e.seq),
            checked: entries.len(),
            computed,
            complete: entries.len() < batch,
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use graftwood_store::DerivedStore;
    use proptest::prelude::*;

    use super::*;
    use crate::InMemoryServer;
    use crate::derive::tests::Depth;
    use crate::testutil::*;

    fn history(server: &InMemoryServer, n: usize) -> Vec<ChangesetId> {
        let mut ids: Vec<ChangesetId> = Vec::new();
        for i in 0..n {
            // Every third changeset merges in an older one.
            let mut parents: Vec<ChangesetId> = ids.last().copied().into_iter().collect();
            if i % 3 == 2 && i >= 3 {
                parents.push(ids[i - 3]);
            }
            ids.push(commit_raw(
                server,
                &parents,
                vec![file("f", &i.to_string())],
                &format!("h{i}"),
            ));
        }
        ids
    }

    fn stored(server: &InMemoryServer, id: &ChangesetId) -> Option<u64> {
        DerivedStore::get(server.meta(), &repo(), Depth::KIND, Depth::VERSION, id)
            .unwrap()
            .map(|b| Depth::decode(&b).unwrap())
    }

    use crate::derive::DerivedType;

    fn run_all<F>(mut batch: F) -> (usize, usize)
    where
        F: FnMut(u64) -> BackfillProgress,
    {
        let (mut seq, mut computed, mut rounds) = (0, 0, 0);
        loop {
            let p = batch(seq);
            computed += p.computed;
            rounds += 1;
            seq = p.scanned_to;
            if p.complete {
                return (computed, rounds);
            }
            assert!(rounds < 1000, "not terminating");
        }
    }

    #[test]
    fn backfill_fills_everything_in_resumable_batches() {
        let server = InMemoryServer::in_memory();
        let ids = history(&server, 50);
        let (computed, rounds) = run_all(|seq| server.backfill::<Depth>(&repo(), seq, 7).unwrap());
        assert_eq!(computed, 50);
        assert_eq!(
            rounds, 8,
            "50 changesets in batches of 7, then an empty tail"
        );
        assert!(ids.iter().all(|id| stored(&server, id).is_some()));

        // Running it again finds nothing to do.
        let (computed, _) = run_all(|seq| server.backfill::<Depth>(&repo(), seq, 7).unwrap());
        assert_eq!(computed, 0);
    }

    #[test]
    fn backfill_after_a_partial_run_computes_only_the_rest() {
        let server = InMemoryServer::in_memory();
        let ids = history(&server, 20);
        server.derived::<Depth>(&repo(), &ids[9]).unwrap();
        let (computed, _) = run_all(|seq| server.backfill::<Depth>(&repo(), seq, 100).unwrap());
        assert_eq!(computed, 10);
    }

    #[test]
    fn an_empty_repository_is_complete_at_once() {
        let server = InMemoryServer::in_memory();
        let p = server.backfill::<Depth>(&repo(), 0, 10).unwrap();
        assert_eq!(
            p,
            BackfillProgress {
                scanned_to: 0,
                checked: 0,
                computed: 0,
                complete: true
            }
        );
    }

    #[test]
    fn verify_reports_missing_and_wrong_values_and_changes_nothing() {
        let server = InMemoryServer::in_memory();
        let ids = history(&server, 12);
        for id in &ids[..8] {
            server.derived::<Depth>(&repo(), id).unwrap();
        }
        // Damage one value.
        DerivedStore::put(
            server.meta(),
            &repo(),
            Depth::KIND,
            Depth::VERSION,
            &ids[4],
            &Depth::encode(&99),
        )
        .unwrap();

        let report = server.verify::<Depth>(&repo(), 0, 100).unwrap();
        assert!(!report.is_clean());
        // A changeset is checked against its parents' stored values, so the
        // direct child of a damaged value is reported too.
        assert_eq!(report.mismatched, [ids[4], ids[5]]);
        assert_eq!(report.missing, ids[8..].to_vec());
        assert!(report.progress.complete);
        // Looking changed nothing. The damaged value is still there.
        assert_eq!(stored(&server, &ids[4]), Some(99));
        assert_eq!(stored(&server, &ids[10]), None);
    }

    #[test]
    fn recompute_repairs_values_that_are_wrong_all_the_way_down() {
        let server = InMemoryServer::in_memory();
        let ids = history(&server, 30);
        server.backfill::<Depth>(&repo(), 0, 100).unwrap();
        // A "bug" stored garbage for every changeset.
        for id in &ids {
            DerivedStore::put(
                server.meta(),
                &repo(),
                Depth::KIND,
                Depth::VERSION,
                id,
                &Depth::encode(&1234),
            )
            .unwrap();
        }
        assert_eq!(
            server
                .verify::<Depth>(&repo(), 0, 100)
                .unwrap()
                .mismatched
                .len(),
            30
        );

        run_all(|seq| server.recompute::<Depth>(&repo(), seq, 4).unwrap());
        let report = server.verify::<Depth>(&repo(), 0, 100).unwrap();
        assert!(report.is_clean(), "{report:?}");
        assert_eq!(stored(&server, &ids[0]), Some(0));
    }

    #[test]
    fn a_failure_part_way_can_be_retried_from_the_last_position() {
        let server = faulty_server();
        let mut ids: Vec<ChangesetId> = Vec::new();
        for i in 0..10 {
            let parents: Vec<ChangesetId> = ids.last().copied().into_iter().collect();
            ids.push(make(
                &server,
                &parents,
                &[("f", &i.to_string())],
                &[],
                &format!("x{i}"),
            ));
        }
        server.meta().fail_derived_put.store(1, Ordering::SeqCst);
        assert!(server.backfill::<Depth>(&repo(), 0, 100).is_err());
        // Nothing is half-written in a way that blocks a retry.
        let p = server.backfill::<Depth>(&repo(), 0, 100).unwrap();
        assert!(p.complete);
        assert!(server.verify::<Depth>(&repo(), 0, 100).unwrap().is_clean());
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(32))]

        #[test]
        fn any_batch_size_gives_the_same_result(n in 1usize..40, batch in 1usize..20) {
            let server = InMemoryServer::in_memory();
            let ids = history(&server, n);
            run_all(|seq| server.backfill::<Depth>(&repo(), seq, batch).unwrap());
            prop_assert!(server.verify::<Depth>(&repo(), 0, 1000).unwrap().is_clean());
            prop_assert!(ids.iter().all(|id| stored(&server, id).is_some()));
        }
    }
}
