//! Reading through the tiers, falling back when one is unavailable (task 6.9,
//! ADR 0046).
//!
//! A client may have a daemon on its node, a regional cache and the server. It
//! reads from the nearest and moves outward when a tier cannot answer: down,
//! unreachable, unhealthy, or sending something that fails verification.
//! Reads that go to a tier cost the tiers above nothing, and a tier that has
//! just failed is not tried again for a short while, so a dead daemon costs
//! one failed connection, not one per object. Writes and everything that is
//! not an immutable object read always go straight to the server.
//!
//! Nothing here is trusted: trees and blobs are verified against their IDs by
//! the connection, whichever tier sent them.

use std::sync::Mutex;
use std::time::{Duration, Instant};

use graftwood_core::{Blob, BlobId, ChangesetId, RepoId, Tree, TreeId};

use crate::ClientError;
use crate::fetch::ObjectSource;

type Result<T> = std::result::Result<T, ClientError>;

/// How long a tier that failed is left alone.
pub const DEFAULT_COOLDOWN: Duration = Duration::from_secs(5);

/// What happened with one tier, for `gw` to show and tests to check.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TierStats {
    pub name: String,
    /// Reads this tier answered.
    pub served: u64,
    /// Times it failed and the read moved on.
    pub failed: u64,
    /// Reads that did not try it because it had just failed.
    pub skipped: u64,
    /// Times it said "no such object" and the next tier was asked to be sure.
    pub absent: u64,
}

struct Slot<S> {
    conn: Option<S>,
    down_until: Option<Instant>,
    stats: TierStats,
}

type Factory<S> = Box<dyn Fn(usize) -> Result<S> + Send + Sync>;

/// Object reads over an ordered list of tiers, nearest first, the server last.
pub struct Fallback<S> {
    factory: Factory<S>,
    slots: Mutex<Vec<Slot<S>>>,
    cooldown: Duration,
}

impl<S> Fallback<S> {
    /// `names` are the tiers, nearest first; `factory(i)` opens a connection
    /// to tier `i`.
    pub fn new(
        names: Vec<String>,
        factory: impl Fn(usize) -> Result<S> + Send + Sync + 'static,
    ) -> Self {
        assert!(!names.is_empty(), "there must be at least the server");
        Self {
            factory: Box::new(factory),
            slots: Mutex::new(
                names
                    .into_iter()
                    .map(|name| Slot {
                        stats: TierStats {
                            name: name.clone(),
                            ..TierStats::default()
                        },
                        conn: None,
                        down_until: None,
                    })
                    .collect(),
            ),
            cooldown: DEFAULT_COOLDOWN,
        }
    }

    pub fn with_cooldown(mut self, cooldown: Duration) -> Self {
        self.cooldown = cooldown;
        self
    }

    pub fn stats(&self) -> Vec<TierStats> {
        self.slots
            .lock()
            .unwrap()
            .iter()
            .map(|s| s.stats.clone())
            .collect()
    }

    /// Ask each tier in turn until one answers. `Ok(None)` from a tier that is
    /// not the last is checked with the next, since a tier's note that an
    /// object is absent can be stale.
    fn read<T>(&self, mut ask: impl FnMut(&mut S) -> Result<Option<T>>) -> Result<Option<T>> {
        let mut slots = self.slots.lock().unwrap();
        let last = slots.len() - 1;
        let now = Instant::now();
        // If every tier is cooling down, try them all anyway.
        let all_down = slots
            .iter()
            .all(|s| s.down_until.is_some_and(|until| until > now));
        let mut last_error: Option<ClientError> = None;
        for i in 0..slots.len() {
            let slot = &mut slots[i];
            if !all_down && slot.down_until.is_some_and(|until| until > now) && i != last {
                slot.stats.skipped += 1;
                continue;
            }
            if slot.conn.is_none() {
                match (self.factory)(i) {
                    Ok(conn) => slot.conn = Some(conn),
                    Err(e) => {
                        slot.stats.failed += 1;
                        slot.down_until = Some(Instant::now() + self.cooldown);
                        last_error = Some(e);
                        continue;
                    }
                }
            }
            match ask(slot.conn.as_mut().expect("connected")) {
                Ok(Some(found)) => {
                    slot.stats.served += 1;
                    slot.down_until = None;
                    return Ok(Some(found));
                }
                Ok(None) => {
                    slot.stats.absent += 1;
                    slot.down_until = None;
                }
                Err(e) => {
                    // Whatever the failure (unreachable, unavailable, an
                    // answer that failed verification), this tier is not
                    // serving this read: leave it for a while, and move on.
                    slot.stats.failed += 1;
                    slot.conn = None;
                    slot.down_until = Some(Instant::now() + self.cooldown);
                    last_error = Some(e);
                }
            }
        }
        // If any tier failed and none found the object, say so: "no such
        // object" is only the answer when every tier said it.
        match last_error {
            Some(e) => Err(e),
            None => Ok(None),
        }
    }
}

impl<S: ObjectSource> ObjectSource for Fallback<S> {
    fn root_tree(&mut self, repo: &RepoId, changeset: &ChangesetId) -> Result<Option<TreeId>> {
        self.read(|c| c.root_tree(repo, changeset))
    }

    fn tree(&mut self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>> {
        self.read(|c| c.tree(repo, id))
    }

    fn blob(&mut self, repo: &RepoId, id: &BlobId) -> Result<Option<(Vec<u8>, Blob)>> {
        self.read(|c| c.blob(repo, id))
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use graftwood_core::Blob;

    use super::*;

    fn repo() -> RepoId {
        RepoId::new("r").unwrap()
    }

    /// A tier that can be made to fail, or to say nothing exists.
    #[derive(Clone)]
    struct Tier {
        down: Arc<AtomicBool>,
        empty: Arc<AtomicBool>,
        reads: Arc<AtomicU64>,
        connects: Arc<AtomicU64>,
        blobs: Arc<HashMap<BlobId, Vec<u8>>>,
    }

    impl Tier {
        fn new(blobs: &[&[u8]]) -> Self {
            Self {
                down: Arc::default(),
                empty: Arc::default(),
                reads: Arc::default(),
                connects: Arc::default(),
                blobs: Arc::new(blobs.iter().map(|b| (BlobId::of(b), b.to_vec())).collect()),
            }
        }
    }

    struct Conn(Tier);

    impl ObjectSource for Conn {
        fn root_tree(&mut self, _: &RepoId, _: &ChangesetId) -> Result<Option<TreeId>> {
            Ok(None)
        }
        fn tree(&mut self, _: &RepoId, _: &TreeId) -> Result<Option<Tree>> {
            Ok(None)
        }
        fn blob(&mut self, _: &RepoId, id: &BlobId) -> Result<Option<(Vec<u8>, Blob)>> {
            self.0.reads.fetch_add(1, Ordering::SeqCst);
            if self.0.down.load(Ordering::SeqCst) {
                return Err(ClientError::Closed);
            }
            if self.0.empty.load(Ordering::SeqCst) {
                return Ok(None);
            }
            Ok(self
                .0
                .blobs
                .get(id)
                .map(|content| (Vec::new(), Blob::new(content.clone()).unwrap())))
        }
    }

    fn fallback(tiers: &[Tier]) -> Fallback<Conn> {
        let names = ["daemon", "cache", "server"][3 - tiers.len()..]
            .iter()
            .map(|n| (*n).to_owned())
            .collect();
        let tiers = tiers.to_vec();
        Fallback::new(names, move |i| {
            tiers[i].connects.fetch_add(1, Ordering::SeqCst);
            if tiers[i].down.load(Ordering::SeqCst) {
                return Err(ClientError::Closed);
            }
            Ok(Conn(tiers[i].clone()))
        })
        .with_cooldown(Duration::from_millis(150))
    }

    fn get(f: &mut Fallback<Conn>, content: &[u8]) -> Result<Option<Vec<u8>>> {
        Ok(f.blob(&repo(), &BlobId::of(content))?
            .map(|(_, b)| b.into_content()))
    }

    #[test]
    fn the_nearest_tier_answers_and_the_others_are_not_asked() {
        let (d, c, s) = (Tier::new(&[b"x"]), Tier::new(&[b"x"]), Tier::new(&[b"x"]));
        let mut f = fallback(&[d.clone(), c.clone(), s.clone()]);
        for _ in 0..5 {
            assert_eq!(get(&mut f, b"x").unwrap().unwrap(), b"x");
        }
        assert_eq!(d.reads.load(Ordering::SeqCst), 5);
        assert_eq!(
            (
                c.reads.load(Ordering::SeqCst),
                s.reads.load(Ordering::SeqCst)
            ),
            (0, 0)
        );
        assert_eq!(
            (
                c.connects.load(Ordering::SeqCst),
                s.connects.load(Ordering::SeqCst)
            ),
            (0, 0)
        );
        assert_eq!(f.stats()[0].served, 5);
    }

    #[test]
    fn a_dead_tier_costs_one_failure_not_one_per_read_and_is_retried_later() {
        let (d, c, s) = (Tier::new(&[b"x"]), Tier::new(&[b"x"]), Tier::new(&[b"x"]));
        d.down.store(true, Ordering::SeqCst);
        let mut f = fallback(&[d.clone(), c.clone(), s.clone()]);
        for _ in 0..20 {
            assert_eq!(get(&mut f, b"x").unwrap().unwrap(), b"x");
        }
        assert_eq!(
            d.connects.load(Ordering::SeqCst),
            1,
            "tried once, then left alone"
        );
        assert_eq!(c.reads.load(Ordering::SeqCst), 20);
        assert_eq!(
            s.reads.load(Ordering::SeqCst),
            0,
            "the server was never needed"
        );
        let stats = f.stats();
        assert_eq!((stats[0].failed, stats[0].skipped), (1, 19));

        // The daemon recovers; after the cooldown it is used again.
        d.down.store(false, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(200));
        get(&mut f, b"x").unwrap();
        assert_eq!(d.reads.load(Ordering::SeqCst), 1);
        assert_eq!(f.stats()[0].served, 1);
    }

    #[test]
    fn a_connection_that_breaks_mid_session_moves_the_read_outward_at_once() {
        let (c, s) = (Tier::new(&[b"x"]), Tier::new(&[b"x"]));
        let mut f = fallback(&[c.clone(), s.clone()]);
        get(&mut f, b"x").unwrap();
        c.down.store(true, Ordering::SeqCst);
        assert_eq!(get(&mut f, b"x").unwrap().unwrap(), b"x");
        assert_eq!(s.reads.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn when_every_tier_is_down_the_last_error_is_returned_and_all_are_retried() {
        let (c, s) = (Tier::new(&[b"x"]), Tier::new(&[b"x"]));
        c.down.store(true, Ordering::SeqCst);
        s.down.store(true, Ordering::SeqCst);
        let mut f = fallback(&[c.clone(), s.clone()]);
        assert!(get(&mut f, b"x").unwrap_err().is_transient());
        // Both are cooling down, yet the next read still tries them.
        s.down.store(false, Ordering::SeqCst);
        assert_eq!(get(&mut f, b"x").unwrap().unwrap(), b"x");
    }

    #[test]
    fn the_server_is_always_tried_even_while_cooling_down() {
        let (c, s) = (Tier::new(&[b"x"]), Tier::new(&[b"x"]));
        s.down.store(true, Ordering::SeqCst);
        c.empty.store(true, Ordering::SeqCst);
        let mut f = fallback(&[c.clone(), s.clone()]);
        assert!(get(&mut f, b"x").is_err());
        s.down.store(false, Ordering::SeqCst);
        assert_eq!(get(&mut f, b"x").unwrap().unwrap(), b"x");
    }

    #[test]
    fn a_tier_that_says_there_is_nothing_is_checked_with_the_next() {
        // The cache holds a stale note of absence; the server has the object.
        let (c, s) = (Tier::new(&[]), Tier::new(&[b"new"]));
        c.empty.store(true, Ordering::SeqCst);
        let mut f = fallback(&[c.clone(), s.clone()]);
        assert_eq!(get(&mut f, b"new").unwrap().unwrap(), b"new");
        assert_eq!(f.stats()[0].absent, 1);
        // Absent everywhere is absent.
        assert_eq!(get(&mut f, b"never").unwrap(), None);
    }

    #[test]
    fn absent_in_one_tier_and_unreachable_above_is_an_error_not_absence() {
        let (c, s) = (Tier::new(&[]), Tier::new(&[b"x"]));
        c.empty.store(true, Ordering::SeqCst);
        s.down.store(true, Ordering::SeqCst);
        let mut f = fallback(&[c, s]);
        assert!(get(&mut f, b"x").unwrap_err().is_transient());
    }
}
