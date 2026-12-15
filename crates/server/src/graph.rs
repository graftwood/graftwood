//! Questions about the changeset graph: ancestry and merge bases (task 3.9).
//!
//! These use the ancestry index (parents and generation numbers, ADR 0012).
//! The generation of a changeset is one more than the largest generation among
//! its parents, so an ancestor always has a strictly smaller generation than
//! its descendant. That lets every search discard whole regions of history
//! without visiting them.

use std::collections::{BinaryHeap, HashMap, HashSet};

use graftwood_core::{ChangesetId, RepoId};
use graftwood_store::{AncestryIndex, BlobStore, MetaStore};

use crate::{Server, ServerError};

/// Marks used while walking down from two changesets at once.
const FROM_A: u8 = 1;
const FROM_B: u8 = 2;
const STALE: u8 = 4;

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// The generation of a changeset that must exist.
    pub(crate) fn generation_of(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<u64, ServerError> {
        AncestryIndex::generation(self.meta(), repo, id)?.ok_or(ServerError::MissingChangeset(*id))
    }

    /// The parents of a changeset that must exist, in order.
    pub(crate) fn parents_of(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<Vec<ChangesetId>, ServerError> {
        #[cfg(test)]
        tests::PARENT_LOOKUPS.with(|c| c.set(c.get() + 1));
        AncestryIndex::parents(self.meta(), repo, id)?.ok_or(ServerError::MissingChangeset(*id))
    }

    /// Whether `ancestor` is reachable from `descendant` by following parents.
    /// A changeset is its own ancestor.
    ///
    /// Where skip lists are stored (task 4.3), runs of single-parent history
    /// are crossed in a logarithmic number of steps. Where they are not, this
    /// walks one step at a time, with the same answer.
    pub fn is_ancestor(
        &self,
        repo: &RepoId,
        ancestor: &ChangesetId,
        descendant: &ChangesetId,
    ) -> Result<bool, ServerError> {
        let target = self.generation_of(repo, ancestor)?;
        let start = self.generation_of(repo, descendant)?;
        if ancestor == descendant {
            return Ok(true);
        }
        if target >= start {
            return Ok(false);
        }

        let mut seen = HashSet::from([*descendant]);
        let mut stack = vec![*descendant];
        'next: while let Some(mut current) = stack.pop() {
            // `current` is above the target's generation. Cross as much
            // single-parent history as the skip lists allow.
            while let Some(list) = self.skip_list(repo, &current)? {
                // Jumping 2^k steps passes only single-parent changesets, each
                // one generation lower than the last, so none of those passed
                // can be at the target's generation. The landing point can be.
                let jump = (0..list.skips.len())
                    .rev()
                    .find(|k| list.generation.saturating_sub(1u64 << k) >= target);
                let Some(k) = jump else { break };
                let landing = list.skips[k];
                if landing == *ancestor {
                    return Ok(true);
                }
                // At the target's generation but not the target, or a
                // changeset another path has already covered: nothing more
                // down this way.
                if list.generation - (1u64 << k) == target || !seen.insert(landing) {
                    continue 'next;
                }
                current = landing;
            }
            for parent in self.parents_of(repo, &current)? {
                if parent == *ancestor {
                    return Ok(true);
                }
                if seen.insert(parent) && self.generation_of(repo, &parent)? > target {
                    stack.push(parent);
                }
            }
        }
        Ok(false)
    }

    /// The plain walk, one parent at a time. The reference the fast version
    /// is tested against.
    #[cfg(test)]
    pub(crate) fn is_ancestor_walk(
        &self,
        repo: &RepoId,
        ancestor: &ChangesetId,
        descendant: &ChangesetId,
    ) -> Result<bool, ServerError> {
        let target = self.generation_of(repo, ancestor)?;
        let start = self.generation_of(repo, descendant)?;
        if ancestor == descendant {
            return Ok(true);
        }
        if target >= start {
            return Ok(false);
        }

        let mut seen = HashSet::from([*descendant]);
        let mut stack = vec![*descendant];
        while let Some(current) = stack.pop() {
            for parent in self.parents_of(repo, &current)? {
                if parent == *ancestor {
                    return Ok(true);
                }
                // Anything at or below the target's generation cannot lead to
                // it, so only walk the part of history above that.
                if seen.insert(parent) && self.generation_of(repo, &parent)? > target {
                    stack.push(parent);
                }
            }
        }
        Ok(false)
    }

    /// The best common ancestors of `a` and `b`: the changesets that are
    /// ancestors of both and are not ancestors of any other such changeset.
    ///
    /// There is usually exactly one. There are none for unrelated histories,
    /// and more than one after criss-cross merges, where two branches have
    /// merged each other. The result is sorted by ID so it is deterministic.
    ///
    /// This walks down from both changesets together, newest first, marking
    /// each changeset with which side reached it. A changeset reached from
    /// both is a common ancestor, and everything beneath it is marked stale so
    /// it is not reported too.
    pub fn merge_bases(
        &self,
        repo: &RepoId,
        a: &ChangesetId,
        b: &ChangesetId,
    ) -> Result<Vec<ChangesetId>, ServerError> {
        self.merge_bases_with(repo, a, b, true)
    }

    /// The same without skip lists. The reference the fast version is tested
    /// against.
    #[cfg(test)]
    pub(crate) fn merge_bases_walk(
        &self,
        repo: &RepoId,
        a: &ChangesetId,
        b: &ChangesetId,
    ) -> Result<Vec<ChangesetId>, ServerError> {
        self.merge_bases_with(repo, a, b, false)
    }

    /// Where a walk handling `id`, with the queue as it stands, may jump to
    /// instead of stepping to its parent: down a run of single-parent
    /// changesets to just above the highest changeset still waiting. Nothing
    /// else can reach what is skipped, since every other walker is below it.
    fn jump_target(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
        queue: &BinaryHeap<(u64, ChangesetId)>,
    ) -> Result<Option<ChangesetId>, ServerError> {
        let Some(&(floor, _)) = queue.peek() else {
            return Ok(None);
        };
        let Some(list) = self.skip_list(repo, id)? else {
            return Ok(None);
        };
        let k = (1..list.skips.len())
            .rev()
            .find(|k| list.generation.saturating_sub(1u64 << k) >= floor);
        Ok(k.map(|k| list.skips[k]))
    }

    fn merge_bases_with(
        &self,
        repo: &RepoId,
        a: &ChangesetId,
        b: &ChangesetId,
        use_skips: bool,
    ) -> Result<Vec<ChangesetId>, ServerError> {
        // Order the work by generation, highest first, so a changeset is
        // always handled after everything that descends from it.
        let mut queue: BinaryHeap<(u64, ChangesetId)> = BinaryHeap::new();
        let mut marks: HashMap<ChangesetId, u8> = HashMap::new();
        let mut found: Vec<ChangesetId> = Vec::new();

        for (id, flag) in [(a, FROM_A), (b, FROM_B)] {
            let generation = self.generation_of(repo, id)?;
            *marks.entry(*id).or_default() |= flag;
            queue.push((generation, *id));
        }

        while queue.iter().any(|(_, id)| marks[id] & STALE == 0) {
            let Some((_, id)) = queue.pop() else { break };
            let mut flags = marks[&id] & (FROM_A | FROM_B | STALE);
            if flags == FROM_A | FROM_B {
                if !found.contains(&id) {
                    found.push(id);
                }
                // Everything below a common ancestor is common too, but not
                // the best one.
                flags |= STALE;
            }
            let next = match use_skips {
                true => self.jump_target(repo, &id, &queue)?,
                false => None,
            };
            let parents = match next {
                Some(landing) => vec![landing],
                None => self.parents_of(repo, &id)?,
            };
            for parent in parents {
                let mark = marks.entry(parent).or_default();
                if *mark & flags == flags {
                    continue;
                }
                *mark |= flags;
                queue.push((self.generation_of(repo, &parent)?, parent));
            }
        }

        // Generation order means a changeset is handled only after everything
        // that descends from it, so this removes nothing. It is kept as a guard
        // in case an index ever hands back inconsistent generation numbers.
        found.retain(|id| marks[id] & STALE == 0);
        found.sort();
        Ok(found)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;

    use proptest::prelude::*;

    use super::*;
    use crate::InMemoryServer;
    use crate::skiplist::Skips;
    use crate::testutil::*;

    thread_local! {
        /// How many times parents were looked up on this thread: the measure
        /// of how much history a query walked.
        pub(super) static PARENT_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    }

    fn lookups<R>(f: impl FnOnce() -> R) -> (R, usize) {
        let before = PARENT_LOOKUPS.with(|c| c.get());
        let out = f();
        (out, PARENT_LOOKUPS.with(|c| c.get()) - before)
    }

    /// A commit with a distinct tag so all of them are different changesets.
    fn node(server: &InMemoryServer, parents: &[ChangesetId], tag: &str) -> ChangesetId {
        commit_raw(server, parents, vec![file(&format!("{tag}.txt"), tag)], tag)
    }

    fn bases(server: &InMemoryServer, a: &ChangesetId, b: &ChangesetId) -> Vec<ChangesetId> {
        server.merge_bases(&repo(), a, b).unwrap()
    }

    #[test]
    fn a_changeset_is_its_own_ancestor_and_ancestry_follows_parents() {
        let server = InMemoryServer::in_memory();
        let a = node(&server, &[], "a");
        let b = node(&server, &[a], "b");
        let c = node(&server, &[b], "c");
        let r = repo();
        for (x, y, expected) in [
            (a, a, true),
            (a, c, true),
            (b, c, true),
            (c, a, false),
            (c, b, false),
            (b, a, false),
        ] {
            assert_eq!(server.is_ancestor(&r, &x, &y).unwrap(), expected);
        }
    }

    #[test]
    fn ancestry_follows_every_parent_of_a_merge() {
        let server = InMemoryServer::in_memory();
        let root = node(&server, &[], "root");
        let left = node(&server, &[root], "left");
        let right = node(&server, &[root], "right");
        let merge = node(&server, &[left, right], "merge");
        let r = repo();
        assert!(server.is_ancestor(&r, &left, &merge).unwrap());
        assert!(server.is_ancestor(&r, &right, &merge).unwrap());
        assert!(server.is_ancestor(&r, &root, &merge).unwrap());
        assert!(!server.is_ancestor(&r, &left, &right).unwrap());
        assert!(!server.is_ancestor(&r, &right, &left).unwrap());
    }

    #[test]
    fn unrelated_histories_are_not_ancestors() {
        let server = InMemoryServer::in_memory();
        let a = node(&server, &[], "a");
        let b = node(&server, &[], "b");
        assert!(!server.is_ancestor(&repo(), &a, &b).unwrap());
        assert!(bases(&server, &a, &b).is_empty());
    }

    #[test]
    fn unknown_changesets_are_errors() {
        let server = InMemoryServer::in_memory();
        let a = node(&server, &[], "a");
        let ghost = ChangesetId::from_bytes([3; 32]);
        assert!(matches!(
            server.is_ancestor(&repo(), &a, &ghost),
            Err(ServerError::MissingChangeset(_))
        ));
        assert!(matches!(
            server.merge_bases(&repo(), &ghost, &a),
            Err(ServerError::MissingChangeset(_))
        ));
    }

    #[test]
    fn the_merge_base_of_a_fork_is_where_it_forked() {
        let server = InMemoryServer::in_memory();
        let root = node(&server, &[], "root");
        let fork = node(&server, &[root], "fork");
        let a1 = node(&server, &[fork], "a1");
        let a2 = node(&server, &[a1], "a2");
        let b1 = node(&server, &[fork], "b1");
        assert_eq!(bases(&server, &a2, &b1), [fork]);
        assert_eq!(bases(&server, &b1, &a2), [fork]);
    }

    #[test]
    fn when_one_side_is_an_ancestor_it_is_the_base() {
        let server = InMemoryServer::in_memory();
        let a = node(&server, &[], "a");
        let b = node(&server, &[a], "b");
        let c = node(&server, &[b], "c");
        assert_eq!(bases(&server, &a, &c), [a]);
        assert_eq!(bases(&server, &c, &b), [b]);
        assert_eq!(bases(&server, &c, &c), [c]);
    }

    #[test]
    fn criss_cross_merges_have_two_bases() {
        let server = InMemoryServer::in_memory();
        let root = node(&server, &[], "root");
        let a1 = node(&server, &[root], "a1");
        let b1 = node(&server, &[root], "b1");
        // Each side merges the other's work.
        let m1 = node(&server, &[a1, b1], "m1");
        let m2 = node(&server, &[b1, a1], "m2");
        let mut expected = vec![a1, b1];
        expected.sort();
        assert_eq!(bases(&server, &m1, &m2), expected);
    }

    #[test]
    fn a_common_ancestor_under_another_is_not_reported() {
        let server = InMemoryServer::in_memory();
        let root = node(&server, &[], "root");
        let shared = node(&server, &[root], "shared");
        let x = node(&server, &[shared], "x");
        let y = node(&server, &[shared], "y");
        // `root` is common too, but `shared` is the best one.
        assert_eq!(bases(&server, &x, &y), [shared]);
    }

    #[test]
    fn long_histories_are_handled_without_walking_the_shared_part() {
        let server = InMemoryServer::in_memory();
        let mut tip = node(&server, &[], "origin");
        for i in 0..1500 {
            tip = node(&server, &[tip], &format!("shared {i}"));
        }
        let fork = tip;
        let (mut a, mut b) = (fork, fork);
        for i in 0..40 {
            a = node(&server, &[a], &format!("a {i}"));
            b = node(&server, &[b], &format!("b {i}"));
        }
        assert_eq!(bases(&server, &a, &b), [fork]);
        assert!(server.is_ancestor(&repo(), &fork, &a).unwrap());
    }

    // ---- against a brute-force reference ----

    /// A random history: node `i` has up to two distinct parents among 0..i.
    fn dag() -> impl Strategy<Value = Vec<Vec<usize>>> {
        (2usize..22).prop_flat_map(|n| {
            (0..n)
                .map(|i| {
                    if i == 0 {
                        Just(Vec::new()).boxed()
                    } else {
                        proptest::collection::btree_set(0..i, 0..=2.min(i))
                            .prop_map(|set| set.into_iter().collect::<Vec<_>>())
                            .boxed()
                    }
                })
                .collect::<Vec<_>>()
        })
    }

    fn build(server: &InMemoryServer, spec: &[Vec<usize>]) -> Vec<ChangesetId> {
        let mut ids: Vec<ChangesetId> = Vec::new();
        for (i, parents) in spec.iter().enumerate() {
            let ps: Vec<ChangesetId> = parents.iter().map(|&p| ids[p]).collect();
            ids.push(node(server, &ps, &format!("n{i}")));
        }
        ids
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
        fn matches_a_brute_force_reference(spec in dag()) {
            let server = InMemoryServer::in_memory();
            let ids = build(&server, &spec);
            let r = repo();
            for a in 0..spec.len() {
                let anc_a = ancestors(&spec, a);
                for b in 0..spec.len() {
                    let anc_b = ancestors(&spec, b);

                    prop_assert_eq!(
                        server.is_ancestor(&r, &ids[a], &ids[b]).unwrap(),
                        anc_b.contains(&a)
                    );

                    let common: BTreeSet<usize> = anc_a.intersection(&anc_b).copied().collect();
                    let mut expected: Vec<ChangesetId> = common
                        .iter()
                        .filter(|&&c| {
                            !common.iter().any(|&d| d != c && ancestors(&spec, d).contains(&c))
                        })
                        .map(|&c| ids[c])
                        .collect();
                    expected.sort();
                    prop_assert_eq!(server.merge_bases(&r, &ids[a], &ids[b]).unwrap(), expected);
                }
            }
        }
    }

    /// Mostly straight runs with occasional merges, as real history is.
    fn linear_heavy() -> impl Strategy<Value = Vec<Vec<usize>>> {
        prop::collection::vec((any::<prop::sample::Index>(), 0u8..8), 1..40).prop_map(|raw| {
            raw.into_iter()
                .enumerate()
                .map(|(i, (pick, chance))| {
                    if i == 0 {
                        vec![]
                    } else if chance == 0 && i > 1 {
                        vec![i - 1, pick.index(i - 1)]
                    } else if chance == 1 && i > 2 {
                        // A fork from an older changeset.
                        vec![pick.index(i - 1)]
                    } else {
                        vec![i - 1]
                    }
                })
                .collect()
        })
    }

    fn reference_bases(
        spec: &[Vec<usize>],
        ids: &[ChangesetId],
        a: usize,
        b: usize,
    ) -> Vec<ChangesetId> {
        let (anc_a, anc_b) = (ancestors(spec, a), ancestors(spec, b));
        let common: BTreeSet<usize> = anc_a.intersection(&anc_b).copied().collect();
        let mut expected: Vec<ChangesetId> = common
            .iter()
            .filter(|&&c| {
                !common
                    .iter()
                    .any(|&d| d != c && ancestors(spec, d).contains(&c))
            })
            .map(|&c| ids[c])
            .collect();
        expected.sort();
        expected
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]

        #[test]
        fn skip_lists_never_change_an_answer(
            spec in linear_heavy(),
            covered in prop::collection::vec(any::<prop::sample::Index>(), 0..8),
        ) {
            let server = InMemoryServer::in_memory();
            let ids = build(&server, &spec);
            let r = repo();
            // Skip lists for only some changesets and their ancestors.
            for pick in &covered {
                server.derived::<Skips>(&r, &ids[pick.index(ids.len())]).unwrap();
            }
            for a in 0..spec.len() {
                for b in 0..spec.len() {
                    let expected = ancestors(&spec, b).contains(&a);
                    prop_assert_eq!(server.is_ancestor(&r, &ids[a], &ids[b]).unwrap(), expected);
                    prop_assert_eq!(server.is_ancestor_walk(&r, &ids[a], &ids[b]).unwrap(), expected);
                    let bases = reference_bases(&spec, &ids, a, b);
                    prop_assert_eq!(server.merge_bases(&r, &ids[a], &ids[b]).unwrap(), bases.clone());
                    prop_assert_eq!(server.merge_bases_walk(&r, &ids[a], &ids[b]).unwrap(), bases);
                }
            }
            // And with every changeset covered.
            for id in &ids {
                server.derived::<Skips>(&r, id).unwrap();
            }
            for a in 0..spec.len() {
                for b in 0..spec.len() {
                    prop_assert_eq!(
                        server.is_ancestor(&r, &ids[a], &ids[b]).unwrap(),
                        ancestors(&spec, b).contains(&a)
                    );
                    prop_assert_eq!(
                        server.merge_bases(&r, &ids[a], &ids[b]).unwrap(),
                        reference_bases(&spec, &ids, a, b)
                    );
                }
            }
        }
    }

    /// A long main line, with a short branch off it near the bottom and
    /// another near the top.
    fn long_history(server: &InMemoryServer, length: usize) -> Vec<ChangesetId> {
        let mut ids: Vec<ChangesetId> = Vec::new();
        for i in 0..length {
            let parents: Vec<ChangesetId> = ids.last().copied().into_iter().collect();
            ids.push(node(server, &parents, &format!("m{i}")));
        }
        ids
    }

    #[test]
    fn with_skip_lists_a_deep_query_walks_a_logarithmic_number_of_steps() {
        let server = InMemoryServer::in_memory();
        let n = 20_000;
        let line = long_history(&server, n);
        let r = repo();
        let deep_branch = node(&server, &[line[10]], "branch-near-bottom");
        let tip_branch = node(&server, &[line[n - 3]], "branch-near-top");
        // (Test histories are written straight to the log, which skips the
        // eager hooks, so derive the lists the way a backfill would.)
        for tip in [line[n - 1], deep_branch, tip_branch] {
            server.derived::<Skips>(&r, &tip).unwrap();
        }

        let (found, steps) = lookups(|| server.is_ancestor(&r, &line[5], &line[n - 1]).unwrap());
        assert!(found);
        assert!(
            steps < 100,
            "{steps} parent lookups for an ancestor query over {n} changesets"
        );

        let (found, steps) =
            lookups(|| server.is_ancestor(&r, &deep_branch, &line[n - 1]).unwrap());
        assert!(!found);
        assert!(steps < 100, "{steps}");

        let (bases, steps) =
            lookups(|| server.merge_bases(&r, &deep_branch, &line[n - 1]).unwrap());
        assert_eq!(bases, [line[10]]);
        assert!(
            steps < 200,
            "{steps} lookups for a merge base {n} changesets down"
        );

        let (bases, steps) = lookups(|| server.merge_bases(&r, &deep_branch, &tip_branch).unwrap());
        assert_eq!(bases, [line[10]]);
        assert!(steps < 200, "{steps}");
    }

    #[test]
    fn without_skip_lists_the_same_queries_still_work_by_walking() {
        let server = InMemoryServer::in_memory();
        let n = 2_000;
        let line = long_history(&server, n);
        let r = repo();
        let branch = node(&server, &[line[10]], "branch");
        let (bases, steps) = lookups(|| server.merge_bases(&r, &branch, &line[n - 1]).unwrap());
        assert_eq!(bases, [line[10]]);
        assert!(steps > 1_000, "the walk is what it always was: {steps}");
    }

    #[test]
    fn merges_in_a_long_history_are_not_skipped_over() {
        // A side branch hangs off the middle of a long line and merges back.
        let server = InMemoryServer::in_memory();
        let r = repo();
        let line = long_history(&server, 500);
        let side = node(&server, &[line[100]], "side");
        let merged = node(&server, &[line[250], side], "merged");
        let mut tip = merged;
        for i in 0..300 {
            tip = node(&server, &[tip], &format!("after{i}"));
        }
        server.derived::<Skips>(&r, &tip).unwrap();
        server.derived::<Skips>(&r, &line[499]).unwrap();
        // `side` is only reachable through the merge, 300 changesets below
        // the tip. A jump that skipped the merge would miss it.
        assert!(server.is_ancestor(&r, &side, &tip).unwrap());
        assert!(server.is_ancestor(&r, &line[100], &tip).unwrap());
        assert!(!server.is_ancestor(&r, &line[400], &tip).unwrap());
        assert_eq!(
            server.merge_bases(&r, &line[499], &tip).unwrap(),
            [line[250]]
        );
    }
}
