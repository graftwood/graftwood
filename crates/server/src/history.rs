//! Paginated history (task 3.11).
//!
//! History is listed newest first, a page at a time, from any changeset. Two
//! views exist. [`HistoryMode::FirstParent`] follows only each changeset's
//! first parent: the line a branch or `main` took, which is what people mostly
//! read in trunk-based work (it skips the individual commits of branches that
//! were merged in). [`HistoryMode::All`] lists every ancestor exactly once.
//!
//! In `All` mode changesets come out highest generation first, with ties
//! broken by ID, so a changeset always appears before every one of its
//! ancestors. Paging resumes from a [`HistoryCursor`] holding only the walk's
//! frontier, so its size depends on how many lines of history run in parallel,
//! not on how far down the page is. This is sound because a changeset is
//! never emitted while one of its descendants is still waiting in the
//! frontier: descendants have strictly higher generations.

use std::collections::{BinaryHeap, HashSet};

use graftwood_core::{Changeset, ChangesetId, RepoId};
use graftwood_store::{BlobStore, MetaStore};

use crate::{Server, ServerError};

/// Which ancestors to list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HistoryMode {
    /// Follow only first parents.
    FirstParent,
    /// Every ancestor, newest first.
    All,
}

/// Where to resume a listing. Opaque to callers, who get one from a page and
/// hand it back unchanged. It can be turned into bytes for storage or the
/// wire.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryCursor {
    frontier: Vec<ChangesetId>,
}

impl HistoryCursor {
    pub fn to_bytes(&self) -> Vec<u8> {
        self.frontier
            .iter()
            .flat_map(|id| id.as_bytes().iter().copied())
            .collect()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ServerError> {
        let (chunks, rest) = bytes.as_chunks::<32>();
        if !rest.is_empty() || chunks.is_empty() {
            return Err(ServerError::BadCursor);
        }
        Ok(Self {
            frontier: chunks.iter().map(|c| ChangesetId::from_bytes(*c)).collect(),
        })
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryEntry {
    pub id: ChangesetId,
    pub changeset: Changeset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HistoryPage {
    pub entries: Vec<HistoryEntry>,
    /// Where to continue, or `None` when the listing is complete.
    pub next: Option<HistoryCursor>,
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// A page of history reachable from `start`, or from `cursor` when
    /// resuming (`start` is then ignored). `limit` is capped by the server's
    /// page limit and is at least 1.
    pub fn history(
        &self,
        repo: &RepoId,
        start: &ChangesetId,
        mode: HistoryMode,
        cursor: Option<&HistoryCursor>,
        limit: usize,
    ) -> Result<HistoryPage, ServerError> {
        let limit = limit.clamp(1, self.limits().max_history_page.max(1));
        let frontier = match cursor {
            Some(cursor) => cursor.frontier.clone(),
            None => vec![*start],
        };
        match mode {
            HistoryMode::FirstParent => self.first_parent_page(repo, frontier, limit),
            HistoryMode::All => self.all_page(repo, frontier, limit),
        }
    }

    fn first_parent_page(
        &self,
        repo: &RepoId,
        frontier: Vec<ChangesetId>,
        limit: usize,
    ) -> Result<HistoryPage, ServerError> {
        let [mut cursor] = frontier[..] else {
            return Err(ServerError::BadCursor);
        };
        let mut entries = Vec::new();
        loop {
            let changeset = self.changeset(repo, &cursor)?;
            let parent = changeset.first_parent().copied();
            entries.push(HistoryEntry {
                id: cursor,
                changeset,
            });
            match parent {
                None => {
                    return Ok(HistoryPage {
                        entries,
                        next: None,
                    });
                }
                Some(parent) if entries.len() == limit => {
                    return Ok(HistoryPage {
                        entries,
                        next: Some(HistoryCursor {
                            frontier: vec![parent],
                        }),
                    });
                }
                Some(parent) => cursor = parent,
            }
        }
    }

    fn all_page(
        &self,
        repo: &RepoId,
        frontier: Vec<ChangesetId>,
        limit: usize,
    ) -> Result<HistoryPage, ServerError> {
        let mut queued: HashSet<ChangesetId> = HashSet::new();
        let mut heap: BinaryHeap<(u64, ChangesetId)> = BinaryHeap::new();
        for id in frontier {
            if queued.insert(id) {
                heap.push((self.generation_of(repo, &id)?, id));
            }
        }

        let mut entries = Vec::new();
        while entries.len() < limit {
            let Some((_, id)) = heap.pop() else { break };
            let changeset = self.changeset(repo, &id)?;
            for parent in changeset.parents() {
                if queued.insert(*parent) {
                    heap.push((self.generation_of(repo, parent)?, *parent));
                }
            }
            entries.push(HistoryEntry { id, changeset });
        }

        let next = if heap.is_empty() {
            None
        } else {
            let mut remaining: Vec<ChangesetId> = heap.into_iter().map(|(_, id)| id).collect();
            remaining.sort();
            Some(HistoryCursor {
                frontier: remaining,
            })
        };
        Ok(HistoryPage { entries, next })
    }

    /// Every page of history from `start` joined together. For callers that
    /// know the history is short, and for tests.
    pub fn full_history(
        &self,
        repo: &RepoId,
        start: &ChangesetId,
        mode: HistoryMode,
    ) -> Result<Vec<HistoryEntry>, ServerError> {
        let mut all = Vec::new();
        let mut cursor = None;
        loop {
            let page = self.history(repo, start, mode, cursor.as_ref(), usize::MAX)?;
            all.extend(page.entries);
            match page.next {
                Some(next) => cursor = Some(next),
                None => return Ok(all),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use proptest::prelude::*;

    use super::*;
    use crate::testutil::*;
    use crate::{InMemoryServer, Limits};

    fn node(server: &InMemoryServer, parents: &[ChangesetId], tag: &str) -> ChangesetId {
        commit_raw(server, parents, vec![file(&format!("{tag}.txt"), tag)], tag)
    }

    fn chain(server: &InMemoryServer, len: usize) -> Vec<ChangesetId> {
        let mut ids: Vec<ChangesetId> = Vec::new();
        for i in 0..len {
            let parents: Vec<ChangesetId> = ids.last().copied().into_iter().collect();
            ids.push(node(server, &parents, &format!("c{i}")));
        }
        ids
    }

    fn ids(entries: &[HistoryEntry]) -> Vec<ChangesetId> {
        entries.iter().map(|e| e.id).collect()
    }

    #[test]
    fn a_linear_history_pages_newest_first() {
        let server = InMemoryServer::in_memory();
        let c = chain(&server, 25);
        let tip = *c.last().unwrap();
        let newest_first: Vec<ChangesetId> = c.iter().rev().copied().collect();

        for mode in [HistoryMode::FirstParent, HistoryMode::All] {
            let mut pages = Vec::new();
            let mut cursor = None;
            loop {
                let page = server
                    .history(&repo(), &tip, mode, cursor.as_ref(), 10)
                    .unwrap();
                pages.push(page.entries.len());
                let done = page.next.is_none();
                cursor = page.next;
                if done {
                    break;
                }
            }
            assert_eq!(pages, [10, 10, 5], "{mode:?}");
            assert_eq!(
                ids(&server.full_history(&repo(), &tip, mode).unwrap()),
                newest_first,
                "{mode:?}"
            );
        }
    }

    #[test]
    fn the_entries_carry_the_changesets() {
        let server = InMemoryServer::in_memory();
        let c = chain(&server, 3);
        let page = server
            .history(&repo(), &c[2], HistoryMode::FirstParent, None, 10)
            .unwrap();
        assert_eq!(page.entries[0].changeset.message(), "c2");
        assert_eq!(page.entries[0].changeset.id(), page.entries[0].id);
        assert!(page.next.is_none());
    }

    #[test]
    fn a_root_is_a_history_of_one() {
        let server = InMemoryServer::in_memory();
        let root = node(&server, &[], "root");
        for mode in [HistoryMode::FirstParent, HistoryMode::All] {
            let page = server.history(&repo(), &root, mode, None, 5).unwrap();
            assert_eq!(ids(&page.entries), [root]);
            assert!(page.next.is_none());
        }
    }

    #[test]
    fn first_parent_history_skips_the_branches_that_were_merged_in() {
        let server = InMemoryServer::in_memory();
        let root = node(&server, &[], "root");
        let main1 = node(&server, &[root], "main1");
        let side1 = node(&server, &[root], "side1");
        let side2 = node(&server, &[side1], "side2");
        let merge = node(&server, &[main1, side2], "merge");
        let main2 = node(&server, &[merge], "main2");

        let line = server
            .full_history(&repo(), &main2, HistoryMode::FirstParent)
            .unwrap();
        assert_eq!(ids(&line), [main2, merge, main1, root]);

        let all = server
            .full_history(&repo(), &main2, HistoryMode::All)
            .unwrap();
        let listed: BTreeSet<ChangesetId> = ids(&all).into_iter().collect();
        assert_eq!(
            listed,
            BTreeSet::from([main2, merge, main1, side2, side1, root])
        );
        assert_eq!(all.len(), 6, "each exactly once");
    }

    #[test]
    fn all_history_lists_a_changeset_before_its_ancestors() {
        let server = InMemoryServer::in_memory();
        let root = node(&server, &[], "root");
        let a = node(&server, &[root], "a");
        let b = node(&server, &[root], "b");
        let m = node(&server, &[a, b], "m");
        let order = ids(&server.full_history(&repo(), &m, HistoryMode::All).unwrap());
        let pos = |id| order.iter().position(|x| *x == id).unwrap();
        assert!(pos(m) < pos(a) && pos(m) < pos(b));
        assert!(pos(a) < pos(root) && pos(b) < pos(root));
    }

    #[test]
    fn page_size_is_capped_and_at_least_one() {
        let server = InMemoryServer::in_memory().with_limits(Limits {
            max_history_page: 4,
            ..Limits::default()
        });
        let c = chain(&server, 10);
        let tip = *c.last().unwrap();
        let page = server
            .history(&repo(), &tip, HistoryMode::All, None, 1000)
            .unwrap();
        assert_eq!(page.entries.len(), 4);
        let page = server
            .history(&repo(), &tip, HistoryMode::All, None, 0)
            .unwrap();
        assert_eq!(page.entries.len(), 1);
    }

    #[test]
    fn a_cursor_survives_a_round_trip_through_bytes() {
        let server = InMemoryServer::in_memory();
        let root = node(&server, &[], "root");
        let a = node(&server, &[root], "a");
        let b = node(&server, &[root], "b");
        let m = node(&server, &[a, b], "m");
        let page = server
            .history(&repo(), &m, HistoryMode::All, None, 2)
            .unwrap();
        let cursor = page.next.unwrap();
        let again = HistoryCursor::from_bytes(&cursor.to_bytes()).unwrap();
        assert_eq!(again, cursor);
        let rest = server
            .history(&repo(), &m, HistoryMode::All, Some(&again), 10)
            .unwrap();
        assert_eq!(rest.entries.len(), 2);
        assert!(rest.next.is_none());
    }

    #[test]
    fn invalid_cursors_are_rejected() {
        assert!(matches!(
            HistoryCursor::from_bytes(&[]),
            Err(ServerError::BadCursor)
        ));
        assert!(matches!(
            HistoryCursor::from_bytes(&[1; 31]),
            Err(ServerError::BadCursor)
        ));
        assert!(matches!(
            HistoryCursor::from_bytes(&[1; 33]),
            Err(ServerError::BadCursor)
        ));

        let server = InMemoryServer::in_memory();
        let c = chain(&server, 3);
        // A first-parent walk has exactly one place to resume.
        let two = HistoryCursor {
            frontier: vec![c[0], c[1]],
        };
        assert!(matches!(
            server.history(&repo(), &c[2], HistoryMode::FirstParent, Some(&two), 5),
            Err(ServerError::BadCursor)
        ));
        // A cursor naming nothing that exists.
        let ghost = HistoryCursor {
            frontier: vec![ChangesetId::from_bytes([6; 32])],
        };
        assert!(matches!(
            server.history(&repo(), &c[2], HistoryMode::All, Some(&ghost), 5),
            Err(ServerError::MissingChangeset(_))
        ));
    }

    #[test]
    fn an_unknown_start_is_an_error() {
        let server = InMemoryServer::in_memory();
        let ghost = ChangesetId::from_bytes([2; 32]);
        for mode in [HistoryMode::FirstParent, HistoryMode::All] {
            assert!(matches!(
                server.history(&repo(), &ghost, mode, None, 5),
                Err(ServerError::MissingChangeset(_))
            ));
        }
    }

    #[test]
    fn a_long_history_pages_without_loading_it_all() {
        let server = InMemoryServer::in_memory();
        let c = chain(&server, 600);
        let tip = *c.last().unwrap();
        let first = server
            .history(&repo(), &tip, HistoryMode::FirstParent, None, 50)
            .unwrap();
        assert_eq!(first.entries.len(), 50);
        let cursor = first.next.unwrap();
        assert_eq!(cursor.to_bytes().len(), 32, "the cursor stays small");
    }

    // ---- paging agrees with a full listing, on random histories ----

    fn dag() -> impl Strategy<Value = Vec<Vec<usize>>> {
        (2usize..20).prop_flat_map(|n| {
            (0..n)
                .map(|i| {
                    if i == 0 {
                        Just(Vec::new()).boxed()
                    } else {
                        proptest::collection::btree_set(0..i, 0..=2.min(i))
                            .prop_map(|s| s.into_iter().collect::<Vec<_>>())
                            .boxed()
                    }
                })
                .collect::<Vec<_>>()
        })
    }

    fn ancestors(spec: &[Vec<usize>], of: usize) -> BTreeSet<usize> {
        let mut out = BTreeSet::from([of]);
        let mut stack = vec![of];
        while let Some(n) = stack.pop() {
            for &p in &spec[n] {
                if out.insert(p) {
                    stack.push(p);
                }
            }
        }
        out
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn pages_add_up_to_exactly_the_ancestors(spec in dag(), page_size in 1usize..7) {
            let server = InMemoryServer::in_memory();
            let mut ids_by_node: Vec<ChangesetId> = Vec::new();
            for (i, parents) in spec.iter().enumerate() {
                let ps: Vec<ChangesetId> = parents.iter().map(|&p| ids_by_node[p]).collect();
                ids_by_node.push(node(&server, &ps, &format!("n{i}")));
            }
            let tip = spec.len() - 1;

            let mut paged = Vec::new();
            let mut cursor = None;
            loop {
                let page = server
                    .history(&repo(), &ids_by_node[tip], HistoryMode::All, cursor.as_ref(), page_size)
                    .unwrap();
                prop_assert!(page.entries.len() <= page_size);
                paged.extend(page.entries.iter().map(|e| e.id));
                match page.next { Some(next) => cursor = Some(next), None => break }
            }

            // Exactly the ancestors, each once.
            let expected: BTreeSet<ChangesetId> =
                ancestors(&spec, tip).into_iter().map(|n| ids_by_node[n]).collect();
            let got: BTreeSet<ChangesetId> = paged.iter().copied().collect();
            prop_assert_eq!(paged.len(), got.len());
            prop_assert_eq!(got, expected);

            // Every changeset comes before all of its ancestors.
            let position: std::collections::HashMap<ChangesetId, usize> =
                paged.iter().enumerate().map(|(i, id)| (*id, i)).collect();
            for (n, parents) in spec.iter().enumerate() {
                if let Some(&pos) = position.get(&ids_by_node[n]) {
                    for &p in parents {
                        prop_assert!(pos < position[&ids_by_node[p]]);
                    }
                }
            }

            // And paging gives the same order as one big page.
            let whole: Vec<ChangesetId> = server
                .history(&repo(), &ids_by_node[tip], HistoryMode::All, None, 1000)
                .unwrap()
                .entries
                .iter()
                .map(|e| e.id)
                .collect();
            prop_assert_eq!(paged, whole);
        }
    }
}
