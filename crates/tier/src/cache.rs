//! The cache tier's object reader: remember what the server says, ask it only
//! for what is not remembered, and never ask twice at once (tasks 6.2 and
//! 6.3, ADR 0043).

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};

use graftwood_client::pool::Coalescer;
use graftwood_client::{ClientError, ErrorCode};
use graftwood_core::{BlobId, Changeset, ChangesetId, RepoId, Tree, TreeId};
use graftwood_proto::wire::WireError;

use crate::handler::ObjectReader;
use crate::store::{Key, Lookup, MemoryStore, ObjectStore, Value};
use crate::upstream::Upstream;

/// What has been done.
#[derive(Default)]
pub struct Counters {
    pub hits: AtomicU64,
    /// Requests that went to the tier above (one per distinct object, however
    /// many clients wanted it at once).
    pub upstream_requests: AtomicU64,
    /// Answers remembered as "there is no such object".
    pub absent_hits: AtomicU64,
    /// Requests that found someone already fetching the same object and
    /// waited for that instead of asking again.
    pub coalesced: AtomicU64,
    /// Requests refused because too many fetches were already under way.
    pub shed: AtomicU64,
}

impl Counters {
    fn bump(counter: &AtomicU64) {
        counter.fetch_add(1, Ordering::Relaxed);
    }

    pub fn hits(&self) -> u64 {
        self.hits.load(Ordering::Relaxed)
    }

    pub fn upstream_requests(&self) -> u64 {
        self.upstream_requests.load(Ordering::Relaxed)
    }

    pub fn coalesced(&self) -> u64 {
        self.coalesced.load(Ordering::Relaxed)
    }

    pub fn shed(&self) -> u64 {
        self.shed.load(Ordering::Relaxed)
    }
}

/// The most fetches from the tier above that may be under way at once.
/// Beyond that a request is refused as unavailable, which keeps a surge (a
/// restart, a thousand clients wanting a thousand things) from becoming an
/// unbounded queue of waiting threads and a flood on the server.
pub const DEFAULT_MAX_IN_FLIGHT: usize = 256;

pub struct CachingReader<U, S = MemoryStore> {
    upstream: U,
    store: S,
    herd: Coalescer<Key, Option<Value>>,
    in_flight: AtomicUsize,
    max_in_flight: usize,
    pub counters: Arc<Counters>,
}

impl<U: Upstream + 'static, S: ObjectStore> CachingReader<U, S> {
    pub fn new(upstream: U, store: S) -> Self {
        Self::with_limit(upstream, store, DEFAULT_MAX_IN_FLIGHT)
    }

    pub fn with_limit(upstream: U, store: S, max_in_flight: usize) -> Self {
        Self {
            upstream,
            store,
            herd: Coalescer::new(),
            in_flight: AtomicUsize::new(0),
            max_in_flight: max_in_flight.max(1),
            counters: Arc::new(Counters::default()),
        }
    }

    pub fn store(&self) -> &S {
        &self.store
    }

    fn remembered(&self, key: &Key) -> Option<Option<Value>> {
        match self.store.get(key) {
            Lookup::Hit(value) => {
                Counters::bump(&self.counters.hits);
                Some(Some(value))
            }
            Lookup::Absent => {
                Counters::bump(&self.counters.absent_hits);
                Some(None)
            }
            Lookup::Miss => None,
        }
    }

    /// Answer from memory, else have the tier above answer once, however many
    /// are asking, and remember the answer, including that there was none.
    fn fetch(
        &self,
        key: Key,
        ask: impl FnOnce(&U) -> Result<Option<Value>, ClientError>,
    ) -> Result<Option<Value>, ClientError> {
        if let Some(answer) = self.remembered(&key) {
            return Ok(answer);
        }
        let (result, leader) = self.herd.run_marked(key.clone(), || {
            // The answer may have arrived while this request was waiting its turn.
            if let Some(answer) = self.remembered(&key) {
                return Ok(answer);
            }
            if self.in_flight.fetch_add(1, Ordering::SeqCst) >= self.max_in_flight {
                self.in_flight.fetch_sub(1, Ordering::SeqCst);
                Counters::bump(&self.counters.shed);
                return Err(ClientError::Server(WireError::new(
                    ErrorCode::Unavailable,
                    "this tier is busy fetching from the one above, try again shortly",
                )));
            }
            Counters::bump(&self.counters.upstream_requests);
            let asked = ask(&self.upstream);
            self.in_flight.fetch_sub(1, Ordering::SeqCst);
            match asked? {
                Some(value) => {
                    self.store.put(key.clone(), value.clone());
                    Ok(Some(value))
                }
                None => {
                    self.store.put_absent(key.clone());
                    Ok(None)
                }
            }
        });
        if !leader {
            Counters::bump(&self.counters.coalesced);
        }
        result
    }
}

impl<U: Upstream + 'static, S: ObjectStore + 'static> ObjectReader for CachingReader<U, S> {
    fn changeset(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<Changeset>, ClientError> {
        let found = self.fetch(Key::Changeset(repo.clone(), *id), |up| {
            Ok(up
                .changeset(repo, id)?
                .map(|c| Value::Changeset(Arc::new(c))))
        })?;
        Ok(found.and_then(|v| match v {
            Value::Changeset(c) => Some(c.as_ref().clone()),
            _ => None,
        }))
    }

    fn root_tree(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Option<TreeId>, ClientError> {
        let found = self.fetch(Key::RootTree(repo.clone(), *changeset), |up| {
            Ok(up.root_tree(repo, changeset)?.map(Value::RootTree))
        })?;
        Ok(found.and_then(|v| match v {
            Value::RootTree(t) => Some(t),
            _ => None,
        }))
    }

    fn tree(&self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>, ClientError> {
        let found = self.fetch(Key::Tree(repo.clone(), *id), |up| {
            Ok(up.tree(repo, id)?.map(|t| Value::Tree(Arc::new(t))))
        })?;
        Ok(found.and_then(|v| match v {
            Value::Tree(t) => Some(t.as_ref().clone()),
            _ => None,
        }))
    }

    fn blob_frame(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Vec<u8>>, ClientError> {
        let found = self.fetch(Key::Blob(repo.clone(), *id), |up| {
            Ok(up.blob_frame(repo, id)?.map(|f| Value::Blob(Arc::new(f))))
        })?;
        Ok(found.and_then(|v| match v {
            Value::Blob(b) => Some(b.as_ref().clone()),
            _ => None,
        }))
    }
}

impl Counters {
    /// Requests answered here (remembered objects, remembered absences, and
    /// those that waited for a fetch already under way) and fetches made of
    /// the tier above. A refused request is neither.
    pub fn answered_here(&self) -> u64 {
        self.hits() + self.absent_hits.load(Ordering::Relaxed) + self.coalesced()
    }

    pub fn hit_rate(&self) -> f64 {
        crate::metrics::hit_rate(self.answered_here(), self.upstream_requests())
    }
}

impl<U: Upstream + 'static, S: ObjectStore> crate::metrics::Metered for CachingReader<U, S> {
    fn report(&self, out: &mut crate::metrics::Prom) {
        let c = &self.counters;
        out.counter(
            "requests_answered_here_total",
            "Object requests answered without asking the tier above.",
            c.answered_here(),
        );
        out.counter(
            "upstream_requests_total",
            "Fetches made of the tier above.",
            c.upstream_requests(),
        );
        out.counter(
            "coalesced_total",
            "Requests that shared a fetch already under way.",
            c.coalesced(),
        );
        out.counter(
            "absent_hits_total",
            "Requests answered from a note that the object does not exist.",
            c.absent_hits.load(Ordering::Relaxed),
        );
        out.counter(
            "shed_total",
            "Requests refused because too many fetches were under way.",
            c.shed(),
        );
        out.gauge("hit_rate", "The share of object requests answered without asking the tier above (target above 0.99).", c.hit_rate());
        out.gauge(
            "upstream_in_flight",
            "Fetches under way now.",
            self.in_flight.load(Ordering::Relaxed),
        );
        self.store.report(out);
    }
}
