//! Skip lists over the changeset graph (task 4.3, ADR 0024).
//!
//! Generation numbers already exist in the ancestry index (ADR 0012): a
//! changeset's generation is one more than the largest of its parents'. This
//! derived type adds jump pointers so a long, straight run of history can be
//! crossed in a logarithmic number of steps.
//!
//! For a changeset `c0` with first-parent chain `c1`, `c2`, ..., the pointer
//! `skips[k]` is `c(2^k)`, and it exists only when `c0` to `c(2^k - 1)` each
//! have exactly one parent. That condition is what makes a jump safe: every
//! changeset skipped over has a single parent, so nothing is hidden on a side
//! branch, the ancestors of `c0` are exactly `c0` to `c(2^k - 1)` plus the
//! ancestors of the target, and generation drops by exactly one per step, so
//! the generation of every skipped changeset is known without visiting it.

use std::sync::Arc;

use graftwood_core::encoding::{DecodeError, Reader, Writer};
use graftwood_core::{Changeset, ChangesetId, RepoId};
use graftwood_store::{BlobStore, MetaStore};

use crate::derive::DerivedType;
use crate::{Server, ServerError};

/// More levels than any history can need (2^62 changesets).
const MAX_LEVELS: usize = 62;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkipList {
    /// The changeset's generation number.
    pub generation: u64,
    /// `skips[k]` is the changeset `2^k` first-parent steps up, when every
    /// changeset from this one up to (not including) it has one parent.
    pub skips: Vec<ChangesetId>,
}

pub struct Skips;

impl DerivedType for Skips {
    type Value = SkipList;
    const KIND: &'static str = "skip-list";
    const VERSION: u32 = 1;

    fn encode(value: &SkipList) -> Vec<u8> {
        let mut w = Writer::default();
        w.varint(value.generation).varint(value.skips.len() as u64);
        for id in &value.skips {
            w.id(id.as_bytes());
        }
        w.finish()
    }

    fn decode(bytes: &[u8]) -> Result<SkipList, DecodeError> {
        let mut r = Reader::new(bytes);
        let generation = r.varint()?;
        let count = r.varint()?;
        // Bounded by the format, and by the bytes present.
        if count > MAX_LEVELS as u64 || count * 32 > r.remaining() as u64 {
            return Err(DecodeError::UnexpectedEof);
        }
        let mut skips = Vec::with_capacity(count as usize);
        for _ in 0..count {
            skips.push(ChangesetId::from_bytes(r.id()?));
        }
        r.finish()?;
        Ok(SkipList { generation, skips })
    }

    fn compute<B: BlobStore, M: MetaStore>(
        server: &Server<B, M>,
        repo: &RepoId,
        id: &ChangesetId,
        changeset: &Changeset,
        parents: &[Arc<SkipList>],
    ) -> Result<SkipList, ServerError> {
        let generation = server.generation_of(repo, id)?;
        let mut skips = Vec::new();
        if let [parent_value] = parents {
            let parent = changeset.parents()[0];
            skips.push(parent);
            // Level 1 is the parent's level 0, and so on: each level is the
            // previous level's target followed by one more of the same step.
            if let Some(next) = parent_value.skips.first() {
                skips.push(*next);
                while skips.len() < MAX_LEVELS {
                    let level = skips.len();
                    let mid = server.derived::<Skips>(repo, &skips[level - 1])?;
                    match mid.skips.get(level - 1) {
                        Some(next) => skips.push(*next),
                        None => break,
                    }
                }
            }
        }
        Ok(SkipList { generation, skips })
    }
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// The stored skip list for a changeset, if it has been derived. Queries
    /// use skip lists where they exist and fall back to walking one step at a
    /// time where they do not, so they are always correct and fast once the
    /// type has been computed (eagerly, or by backfill).
    #[allow(dead_code)] // Used by the queries in task 4.4.
    pub(crate) fn skip_list(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<Option<Arc<SkipList>>, ServerError> {
        self.derived_stored::<Skips>(repo, id)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::InMemoryServer;
    use crate::testutil::*;

    /// The definition, applied literally.
    fn naive(server: &InMemoryServer, id: &ChangesetId) -> Vec<ChangesetId> {
        let mut out = Vec::new();
        for k in 0..MAX_LEVELS {
            let steps = 1usize << k;
            let mut cursor = *id;
            let mut ok = true;
            for _ in 0..steps {
                let parents = server.parents_of(&repo(), &cursor).unwrap();
                if parents.len() != 1 {
                    ok = false;
                    break;
                }
                cursor = parents[0];
            }
            if !ok {
                break;
            }
            out.push(cursor);
        }
        out
    }

    fn linear(server: &InMemoryServer, n: usize) -> Vec<ChangesetId> {
        let mut ids: Vec<ChangesetId> = Vec::new();
        for i in 0..n {
            let parents: Vec<ChangesetId> = ids.last().copied().into_iter().collect();
            ids.push(commit_raw(
                server,
                &parents,
                vec![file("f", &i.to_string())],
                &format!("l{i}"),
            ));
        }
        ids
    }

    #[test]
    fn a_straight_history_has_pointers_at_every_power_of_two() {
        let server = InMemoryServer::in_memory();
        let ids = linear(&server, 70);
        let top = server.derived::<Skips>(&repo(), &ids[69]).unwrap();
        assert_eq!(top.generation, 70, "generations start at 1");
        // 69 steps to the root: pointers for 1, 2, 4, 8, 16, 32 and 64.
        assert_eq!(top.skips.len(), 7);
        for (k, target) in top.skips.iter().enumerate() {
            assert_eq!(*target, ids[69 - (1 << k)]);
        }
        let root = server.derived::<Skips>(&repo(), &ids[0]).unwrap();
        assert_eq!((root.generation, root.skips.len()), (1, 0));
    }

    #[test]
    fn merges_end_the_pointers_that_would_cross_them() {
        let server = InMemoryServer::in_memory();
        let a = commit_raw(&server, &[], vec![file("a", "1")], "a");
        let b = commit_raw(&server, &[a], vec![file("b", "1")], "b");
        let side = commit_raw(&server, &[a], vec![file("s", "1")], "side");
        let m = commit_raw(&server, &[b, side], vec![file("m", "1")], "merge");
        let x = commit_raw(&server, &[m], vec![file("x", "1")], "x");
        let y = commit_raw(&server, &[x], vec![file("y", "1")], "y");

        // A merge has no pointers: its other parent is a branch to follow.
        assert!(
            server
                .derived::<Skips>(&repo(), &m)
                .unwrap()
                .skips
                .is_empty()
        );
        // x can jump to the merge but no further.
        assert_eq!(server.derived::<Skips>(&repo(), &x).unwrap().skips, [m]);
        // y reaches x, then the merge (two steps, crossing only x). A third
        // level would have to cross the merge itself, which is not allowed.
        assert_eq!(server.derived::<Skips>(&repo(), &y).unwrap().skips, [x, m]);
    }

    #[test]
    fn encoding_round_trips_and_rejects_nonsense() {
        let value = SkipList {
            generation: 123_456,
            skips: vec![
                ChangesetId::from_bytes([1; 32]),
                ChangesetId::from_bytes([2; 32]),
            ],
        };
        assert_eq!(Skips::decode(&Skips::encode(&value)).unwrap(), value);
        let empty = SkipList {
            generation: 0,
            skips: vec![],
        };
        assert_eq!(Skips::decode(&Skips::encode(&empty)).unwrap(), empty);

        let encoded = Skips::encode(&value);
        for len in 0..encoded.len() {
            assert!(Skips::decode(&encoded[..len]).is_err(), "prefix {len}");
        }
        let mut longer = encoded.clone();
        longer.push(0);
        assert!(Skips::decode(&longer).is_err());
        // A huge claimed count with no data behind it.
        let mut w = Writer::default();
        w.varint(1).varint(u64::MAX);
        assert!(Skips::decode(&w.finish()).is_err());
        let mut w = Writer::default();
        w.varint(1).varint(63);
        assert!(Skips::decode(&w.finish()).is_err());
    }

    #[test]
    fn the_stored_generation_matches_the_ancestry_index() {
        let server = InMemoryServer::in_memory();
        let ids = linear(&server, 5);
        for id in &ids {
            let value = server.derived::<Skips>(&repo(), id).unwrap();
            assert_eq!(value.generation, server.generation_of(&repo(), id).unwrap());
        }
    }

    #[test]
    fn eager_skip_lists_are_ready_after_creation() {
        let server = InMemoryServer::in_memory().with_eager::<Skips>();
        let a = make(&server, &[], &[("a", "1")], &[], "a");
        let b = make(&server, &[a], &[("b", "1")], &[], "b");
        assert_eq!(server.skip_list(&repo(), &b).unwrap().unwrap().skips, [a]);
    }

    fn dag() -> impl Strategy<Value = Vec<Vec<usize>>> {
        // Mostly straight runs with occasional merges, as real history is.
        prop::collection::vec((any::<prop::sample::Index>(), 0u8..10), 1..80).prop_map(|raw| {
            raw.into_iter()
                .enumerate()
                .map(|(i, (pick, chance))| {
                    if i == 0 {
                        vec![]
                    } else if chance == 0 && i > 1 {
                        let other = pick.index(i - 1);
                        vec![i - 1, other]
                    } else {
                        vec![i - 1]
                    }
                })
                .collect()
        })
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(64))]

        #[test]
        fn skip_lists_match_the_definition_on_any_history(spec in dag()) {
            let server = InMemoryServer::in_memory();
            let mut ids: Vec<ChangesetId> = Vec::new();
            for (i, parents) in spec.iter().enumerate() {
                let parent_ids: Vec<ChangesetId> = parents.iter().map(|p| ids[*p]).collect();
                ids.push(commit_raw(&server, &parent_ids, vec![file("f", &i.to_string())], &format!("p{i}")));
            }
            // Derive in a scrambled order, so lists are built over a mix of
            // stored and missing ancestors.
            for i in (0..ids.len()).rev().step_by(3).chain(0..ids.len()) {
                let value = server.derived::<Skips>(&repo(), &ids[i]).unwrap();
                prop_assert_eq!(&value.skips, &naive(&server, &ids[i]));
            }
        }
    }
}
