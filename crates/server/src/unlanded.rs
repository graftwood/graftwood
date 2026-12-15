//! Landed and unlanded changesets (task 3.7, ADR 0019).
//!
//! There are no per-change refs: refs are only `main` and `release/*`. All the
//! in-flight work of agents and CI jobs exists as changesets that no ref points
//! at, found by their IDs. This module gives that work a definition and makes
//! it visible.
//!
//! A changeset is **landed** if some ref can reach it: it is that ref's value
//! or one of its ancestors. Everything else is **unlanded**. Unlanded work is
//! fully usable (it can be read, diffed, merged and landed), and stays in the
//! log until the cleanup of task 8.4 removes what has been abandoned.
//!
//! Landing a rebased copy lands the copy, not the original. After a stale
//! landing the original changeset is unlanded even though its work is on
//! `main`. It is superseded, and is exactly the kind of leftover cleanup
//! exists for.

use graftwood_core::{ChangesetId, RepoId};
use graftwood_store::{BlobStore, ChangesetLog, LogEntry, MetaStore};

use crate::{Server, ServerError};

/// A page of unlanded changesets.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnlandedPage {
    /// Unlanded changesets in log order.
    pub entries: Vec<LogEntry>,
    /// The last log position this call looked at. Pass it as `after_seq` to
    /// continue. A call stops early once it has `limit` results or has looked
    /// at as many entries as the server allows, so a page may hold fewer than
    /// `limit` entries and still not be the last.
    pub scanned_to: u64,
    /// Whether the end of the log was reached.
    pub complete: bool,
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// Whether any ref can reach `id`.
    pub fn is_landed(&self, repo: &RepoId, id: &ChangesetId) -> Result<bool, ServerError> {
        let heads: Vec<ChangesetId> = self
            .list_refs(repo)?
            .into_iter()
            .map(|(_, head)| head)
            .collect();
        self.reachable_from_any(repo, id, &heads)
    }

    fn reachable_from_any(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
        heads: &[ChangesetId],
    ) -> Result<bool, ServerError> {
        let generation = self.generation_of(repo, id)?;
        for head in heads {
            // A head older than `id` cannot descend from it.
            if self.generation_of(repo, head)? >= generation && self.is_ancestor(repo, id, head)? {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Changesets no ref can reach, in the order they were created, starting
    /// after log position `after_seq` (0 for the beginning).
    ///
    /// This looks at the log entry by entry, so on a very large repository
    /// each call examines a bounded number of entries and reports where it
    /// stopped. Call again from there until `complete`.
    pub fn list_unlanded(
        &self,
        repo: &RepoId,
        after_seq: u64,
        limit: usize,
    ) -> Result<UnlandedPage, ServerError> {
        let limit = limit.clamp(1, self.limits().max_history_page.max(1));
        let budget = self.limits().max_unlanded_scan.max(1);
        let heads: Vec<ChangesetId> = self
            .list_refs(repo)?
            .into_iter()
            .map(|(_, head)| head)
            .collect();

        let mut entries = Vec::new();
        let mut scanned_to = after_seq;
        let mut looked_at = 0;
        while entries.len() < limit && looked_at < budget {
            let chunk =
                ChangesetLog::scan(self.meta(), repo, scanned_to, 256.min(budget - looked_at))?;
            if chunk.is_empty() {
                return Ok(UnlandedPage {
                    entries,
                    scanned_to,
                    complete: true,
                });
            }
            for entry in chunk {
                scanned_to = entry.seq;
                looked_at += 1;
                if !self.reachable_from_any(repo, &entry.id, &heads)? {
                    entries.push(entry);
                    if entries.len() == limit {
                        break;
                    }
                }
            }
        }
        // Whether anything is left after where we stopped.
        let complete = ChangesetLog::scan(self.meta(), repo, scanned_to, 1)?.is_empty();
        Ok(UnlandedPage {
            entries,
            scanned_to,
            complete,
        })
    }
}

#[cfg(test)]
mod tests {
    use graftwood_core::RefName;

    use super::*;
    use crate::testutil::*;
    use crate::{InMemoryServer, LandOutcome, Limits, MoveMode};

    fn main_ref() -> RefName {
        RefName::new("main").unwrap()
    }

    fn all_unlanded(server: &InMemoryServer) -> Vec<ChangesetId> {
        let mut out = Vec::new();
        let mut after = 0;
        loop {
            let page = server.list_unlanded(&repo(), after, 4).unwrap();
            out.extend(page.entries.iter().map(|e| e.id));
            after = page.scanned_to;
            if page.complete {
                return out;
            }
        }
    }

    #[test]
    fn with_no_refs_everything_is_unlanded() {
        let server = InMemoryServer::in_memory();
        let a = make(&server, &[], &[("a", "1")], &[], "a");
        let b = make(&server, &[a], &[("b", "2")], &[], "b");
        assert!(!server.is_landed(&repo(), &a).unwrap());
        assert_eq!(all_unlanded(&server), [a, b]);
    }

    #[test]
    fn what_a_ref_reaches_is_landed() {
        let server = InMemoryServer::in_memory();
        let a = make(&server, &[], &[("a", "1")], &[], "a");
        let b = make(&server, &[a], &[("b", "2")], &[], "b");
        let c = make(&server, &[b], &[("c", "3")], &[], "c");
        let side = make(&server, &[a], &[("s", "s")], &[], "side");
        server.land(&repo(), &b, &main_ref()).unwrap();

        for landed in [a, b] {
            assert!(server.is_landed(&repo(), &landed).unwrap());
        }
        for unlanded in [c, side] {
            assert!(!server.is_landed(&repo(), &unlanded).unwrap());
        }
        assert_eq!(all_unlanded(&server), [c, side]);
    }

    #[test]
    fn any_ref_counts() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("f", "1")], &[], "base");
        let on_release = make(&server, &[base], &[("r", "r")], &[], "release work");
        let on_main = make(&server, &[base], &[("m", "m")], &[], "main work");
        server.land(&repo(), &on_main, &main_ref()).unwrap();
        server
            .move_ref(
                &repo(),
                &RefName::new("release/1").unwrap(),
                None,
                on_release,
                MoveMode::FastForwardOnly,
            )
            .unwrap();
        assert!(server.is_landed(&repo(), &on_release).unwrap());
        assert!(server.is_landed(&repo(), &on_main).unwrap());
        assert!(all_unlanded(&server).is_empty());
    }

    #[test]
    fn the_original_of_a_rebased_landing_is_left_unlanded() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("s", "s")], &[], "base");
        server.land(&repo(), &base, &main_ref()).unwrap();
        let a = make(&server, &[base], &[("a", "a")], &[], "a");
        let b = make(&server, &[base], &[("b", "b")], &[], "b");
        server.land(&repo(), &a, &main_ref()).unwrap();
        let LandOutcome::Landed { tip: b_copy, .. } =
            server.land(&repo(), &b, &main_ref()).unwrap()
        else {
            panic!("expected a landing");
        };

        assert!(server.is_landed(&repo(), &b_copy).unwrap());
        // `b`'s work is on main, but `b` itself is superseded by its copy.
        assert!(!server.is_landed(&repo(), &b).unwrap());
        assert_eq!(all_unlanded(&server), [b]);
    }

    #[test]
    fn unlanded_work_is_still_fully_usable() {
        let server = InMemoryServer::in_memory();
        let base = make(&server, &[], &[("f", "1")], &[], "base");
        server.land(&repo(), &base, &main_ref()).unwrap();
        let work = make(&server, &[base], &[("g", "2")], &[], "in flight");
        assert!(!server.is_landed(&repo(), &work).unwrap());
        // Readable, diffable and landable by ID alone.
        assert_eq!(contents(&server, &work).len(), 2);
        assert_eq!(
            server.diff_changesets(&repo(), &base, &work).unwrap().len(),
            1
        );
        assert!(matches!(
            server.land(&repo(), &work, &main_ref()).unwrap(),
            LandOutcome::Landed { .. }
        ));
        assert!(server.is_landed(&repo(), &work).unwrap());
    }

    #[test]
    fn listing_resumes_from_where_it_stopped() {
        let server = InMemoryServer::in_memory();
        let mut ids: Vec<ChangesetId> = Vec::new();
        for i in 0..30 {
            let parents: Vec<ChangesetId> = ids.last().copied().into_iter().collect();
            ids.push(make(
                &server,
                &parents,
                &[(&format!("f{i}"), "x")],
                &[],
                &format!("c{i}"),
            ));
        }
        // The first ten landed.
        server.land(&repo(), &ids[9], &main_ref()).unwrap();

        let mut pages = Vec::new();
        let mut after = 0;
        let mut found = Vec::new();
        loop {
            let page = server.list_unlanded(&repo(), after, 7).unwrap();
            pages.push(page.entries.len());
            found.extend(page.entries.iter().map(|e| e.id));
            after = page.scanned_to;
            if page.complete {
                break;
            }
        }
        assert_eq!(found, ids[10..]);
        assert_eq!(
            pages,
            [7, 7, 6],
            "complete is reported with the last entries"
        );
    }

    #[test]
    fn a_call_looks_at_a_bounded_number_of_entries() {
        let server = InMemoryServer::in_memory().with_limits(Limits {
            max_unlanded_scan: 5,
            ..Limits::default()
        });
        let mut ids: Vec<ChangesetId> = Vec::new();
        for i in 0..20 {
            let parents: Vec<ChangesetId> = ids.last().copied().into_iter().collect();
            ids.push(make(
                &server,
                &parents,
                &[(&format!("f{i}"), "x")],
                &[],
                &format!("c{i}"),
            ));
        }
        server.land(&repo(), &ids[14], &main_ref()).unwrap();

        // The first 15 are landed, so a call that may look at only 5 finds none
        // yet, and says where it stopped rather than claiming to be done.
        let page = server.list_unlanded(&repo(), 0, 100).unwrap();
        assert!(page.entries.is_empty());
        assert_eq!(page.scanned_to, 5);
        assert!(!page.complete);
        // Following the cursor eventually reaches the unlanded tail.
        let mut after = page.scanned_to;
        let mut found = Vec::new();
        loop {
            let page = server.list_unlanded(&repo(), after, 100).unwrap();
            found.extend(page.entries.iter().map(|e| e.id));
            after = page.scanned_to;
            if page.complete {
                break;
            }
        }
        assert_eq!(found, ids[15..]);
    }

    #[test]
    fn an_empty_repository_has_nothing_unlanded() {
        let server = InMemoryServer::in_memory();
        let page = server.list_unlanded(&repo(), 0, 10).unwrap();
        assert!(page.entries.is_empty() && page.complete);
    }

    #[test]
    fn an_unknown_changeset_is_an_error() {
        let server = InMemoryServer::in_memory();
        assert!(matches!(
            server.is_landed(&repo(), &ChangesetId::from_bytes([1; 32])),
            Err(ServerError::MissingChangeset(_))
        ));
    }
}
