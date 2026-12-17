//! What a tier remembers.

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use graftwood_core::{BlobId, Changeset, ChangesetId, RepoId, Tree, TreeId};

/// What is asked for. Objects are immutable and named by content, so an entry
/// is right for as long as it exists; only absence can change.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Key {
    Changeset(RepoId, ChangesetId),
    RootTree(RepoId, ChangesetId),
    Tree(RepoId, TreeId),
    Blob(RepoId, BlobId),
}

#[derive(Clone, Debug)]
pub enum Value {
    Changeset(Arc<Changeset>),
    RootTree(TreeId),
    Tree(Arc<Tree>),
    /// A blob's storage frame, which is what is sent as it is.
    Blob(Arc<Vec<u8>>),
}

impl Value {
    /// Roughly how much memory this holds, for the bound.
    pub fn size(&self) -> usize {
        match self {
            Self::Changeset(c) => {
                256 + c.changes().len() * 96 + c.message().len() + c.author().len()
            }
            Self::RootTree(_) => 32,
            Self::Tree(t) => 64 + t.len() * 96,
            Self::Blob(b) => b.len(),
        }
    }
}

/// What a lookup found.
#[derive(Clone, Debug)]
pub enum Lookup {
    Hit(Value),
    /// Recently asked for and not there. The tier above said so and it will
    /// be asked again after a short time, since an object can be uploaded.
    Absent,
    Miss,
}

/// Somewhere a tier keeps what it has been told.
pub trait ObjectStore: Send + Sync {
    fn get(&self, key: &Key) -> Lookup;
    /// Remember an object. Returns whether it was kept.
    fn put(&self, key: Key, value: Value) -> bool;
    /// Remember that the tier above has no such object.
    fn put_absent(&self, key: Key);
    /// Report what the store holds and has evicted.
    fn report(&self, _out: &mut crate::metrics::Prom) {}
}

impl ObjectStore for MemoryStore {
    fn get(&self, key: &Key) -> Lookup {
        MemoryStore::get(self, key)
    }

    fn put(&self, key: Key, value: Value) -> bool {
        MemoryStore::put(self, key, value)
    }

    fn put_absent(&self, key: Key) {
        MemoryStore::put_absent(self, key);
    }

    fn report(&self, out: &mut crate::metrics::Prom) {
        let s = self.stats();
        out.gauge("store_memory_bytes", "Bytes held in memory.", s.bytes);
        out.gauge(
            "store_memory_limit_bytes",
            "The memory bound.",
            self.max_bytes(),
        );
        out.gauge("store_memory_entries", "Entries held in memory.", s.entries);
        out.counter(
            "store_memory_evictions_total",
            "Entries evicted from memory.",
            s.evictions,
        );
        out.counter(
            "store_memory_rejected_total",
            "Objects too big to keep in memory.",
            s.rejected,
        );
    }
}

const NIL: usize = usize::MAX;

/// What each entry costs beyond its content: the key, the map and list links.
const OVERHEAD: usize = 160;

/// An object may take at most this share of the store.
const MAX_ENTRY_SHARE: usize = 4;

/// The share of the store the protected segment may hold.
const PROTECTED_SHARE: usize = 80;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Segment {
    /// Seen once. These go first, so a scan of things that are never wanted
    /// again cannot push out what is wanted often.
    Probation,
    /// Seen more than once.
    Protected,
}

enum Slot {
    Object(Value),
    Absent(Instant),
}

struct Entry {
    key: Key,
    slot: Slot,
    size: usize,
    segment: Segment,
    prev: usize,
    next: usize,
}

/// A doubly linked list threaded through the slab, most recent at the head.
struct List {
    head: usize,
    tail: usize,
    bytes: usize,
}

impl List {
    fn new() -> Self {
        Self {
            head: NIL,
            tail: NIL,
            bytes: 0,
        }
    }
}

struct Inner {
    map: HashMap<Key, usize>,
    slab: Vec<Option<Entry>>,
    free: Vec<usize>,
    probation: List,
    protected: List,
    evictions: u64,
    evicted_bytes: u64,
    rejected: u64,
}

impl Inner {
    fn entry(&mut self, i: usize) -> &mut Entry {
        self.slab[i].as_mut().expect("a live entry")
    }

    fn list(&mut self, segment: Segment) -> &mut List {
        match segment {
            Segment::Probation => &mut self.probation,
            Segment::Protected => &mut self.protected,
        }
    }

    fn unlink(&mut self, i: usize) {
        let (prev, next, segment, size) = {
            let e = self.entry(i);
            (e.prev, e.next, e.segment, e.size)
        };
        if prev != NIL {
            self.entry(prev).next = next;
        } else {
            self.list(segment).head = next;
        }
        if next != NIL {
            self.entry(next).prev = prev;
        } else {
            self.list(segment).tail = prev;
        }
        self.list(segment).bytes -= size;
    }

    fn push_front(&mut self, i: usize, segment: Segment) {
        let head = self.list(segment).head;
        {
            let e = self.entry(i);
            e.segment = segment;
            e.prev = NIL;
            e.next = head;
        }
        if head != NIL {
            self.entry(head).prev = i;
        } else {
            self.list(segment).tail = i;
        }
        let size = self.entry(i).size;
        let list = self.list(segment);
        list.head = i;
        list.bytes += size;
    }

    fn remove(&mut self, i: usize) -> Entry {
        self.unlink(i);
        let entry = self.slab[i].take().expect("a live entry");
        self.map.remove(&entry.key);
        self.free.push(i);
        entry
    }

    fn insert(&mut self, key: Key, slot: Slot, size: usize) {
        let entry = Entry {
            key: key.clone(),
            slot,
            size,
            segment: Segment::Probation,
            prev: NIL,
            next: NIL,
        };
        let i = match self.free.pop() {
            Some(i) => {
                self.slab[i] = Some(entry);
                i
            }
            None => {
                self.slab.push(Some(entry));
                self.slab.len() - 1
            }
        };
        self.map.insert(key, i);
        self.push_front(i, Segment::Probation);
    }

    fn bytes(&self) -> usize {
        self.probation.bytes + self.protected.bytes
    }

    /// Evict until `needed` more bytes fit: from probation first, oldest
    /// first, and only then from protected.
    fn make_room(&mut self, needed: usize, max: usize) {
        while self.bytes() + needed > max {
            let victim = if self.probation.tail != NIL {
                self.probation.tail
            } else {
                self.protected.tail
            };
            if victim == NIL {
                break;
            }
            let evicted = self.remove(victim);
            self.evictions += 1;
            self.evicted_bytes += evicted.size as u64;
        }
    }

    /// Keep the protected segment within its share by sending its oldest back
    /// to probation, where they have one more chance.
    fn rebalance(&mut self, max: usize) {
        let cap = max / 100 * PROTECTED_SHARE;
        while self.protected.bytes > cap && self.protected.tail != NIL {
            let i = self.protected.tail;
            self.unlink(i);
            self.push_front(i, Segment::Probation);
        }
    }
}

/// What the store has done.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct StoreStats {
    pub bytes: usize,
    pub entries: usize,
    pub evictions: u64,
    pub evicted_bytes: u64,
    /// Objects not admitted because they were too big for the store.
    pub rejected: u64,
}

/// A bounded in-memory store with a segmented LRU policy (ADR 0043).
///
/// New objects enter a probation segment. One that is asked for again moves to
/// a protected segment. When room is needed, probation goes first, oldest
/// first. So an object that is wanted often survives a long run of objects
/// each wanted once, which a plain least-recently-used list would lose. The
/// byte bound is a hard limit that every insertion keeps: the store never
/// holds more than `max_bytes`, counting a fixed overhead per entry as well as
/// its content.
pub struct MemoryStore {
    inner: Mutex<Inner>,
    max_bytes: usize,
    absent_ttl: Duration,
}

impl MemoryStore {
    pub fn new(max_bytes: usize, absent_ttl: Duration) -> Self {
        Self {
            inner: Mutex::new(Inner {
                map: HashMap::new(),
                slab: Vec::new(),
                free: Vec::new(),
                probation: List::new(),
                protected: List::new(),
                evictions: 0,
                evicted_bytes: 0,
                rejected: 0,
            }),
            max_bytes,
            absent_ttl,
        }
    }

    pub fn max_bytes(&self) -> usize {
        self.max_bytes
    }

    pub fn get(&self, key: &Key) -> Lookup {
        let mut inner = self.inner.lock().unwrap();
        let Some(&i) = inner.map.get(key) else {
            return Lookup::Miss;
        };
        let (expired, absent, value) = match &inner.entry(i).slot {
            Slot::Object(v) => (false, false, Some(v.clone())),
            Slot::Absent(at) => (at.elapsed() >= self.absent_ttl, true, None),
        };
        if expired {
            inner.remove(i);
            return Lookup::Miss;
        }
        if absent {
            return Lookup::Absent;
        }
        // Used again: it has earned protection, and is the freshest thing in it.
        inner.unlink(i);
        inner.push_front(i, Segment::Protected);
        let max = self.max_bytes;
        inner.rebalance(max);
        Lookup::Hit(value.expect("an object"))
    }

    /// Remember an object. Returns whether it was kept.
    pub fn put(&self, key: Key, value: Value) -> bool {
        let size = value.size() + OVERHEAD;
        self.admit(key, Slot::Object(value), size)
    }

    /// Remember that the tier above has no such object.
    pub fn put_absent(&self, key: Key) {
        self.admit(key, Slot::Absent(Instant::now()), OVERHEAD);
    }

    fn admit(&self, key: Key, slot: Slot, size: usize) -> bool {
        let mut inner = self.inner.lock().unwrap();
        if size > self.max_bytes / MAX_ENTRY_SHARE {
            inner.rejected += 1;
            return false;
        }
        if let Some(&old) = inner.map.get(&key) {
            inner.remove(old);
        }
        inner.make_room(size, self.max_bytes);
        inner.insert(key, slot, size);
        true
    }

    pub fn bytes(&self) -> usize {
        self.inner.lock().unwrap().bytes()
    }

    pub fn len(&self) -> usize {
        self.inner.lock().unwrap().map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn stats(&self) -> StoreStats {
        let inner = self.inner.lock().unwrap();
        StoreStats {
            bytes: inner.bytes(),
            entries: inner.map.len(),
            evictions: inner.evictions,
            evicted_bytes: inner.evicted_bytes,
            rejected: inner.rejected,
        }
    }

    /// Check the store's own bookkeeping, for tests: the byte counts agree
    /// with the entries, the lists agree with the map, and the bound holds.
    #[doc(hidden)]
    pub fn check_invariants(&self) {
        let mut inner = self.inner.lock().unwrap();
        let (mut total, mut seen) = (0usize, 0usize);
        for segment in [Segment::Probation, Segment::Protected] {
            let (mut at, mut bytes, mut prev) = (inner.list(segment).head, 0usize, NIL);
            while at != NIL {
                let e = inner.entry(at);
                assert_eq!(e.prev, prev, "links agree");
                assert!(
                    e.segment == segment,
                    "an entry is in the list of its segment"
                );
                bytes += e.size;
                seen += 1;
                prev = at;
                at = e.next;
            }
            assert_eq!(inner.list(segment).tail, prev, "the tail is the last entry");
            assert_eq!(
                inner.list(segment).bytes,
                bytes,
                "list bytes agree with its entries"
            );
            total += bytes;
        }
        assert_eq!(
            seen,
            inner.map.len(),
            "every entry is in a list and the map"
        );
        assert!(
            total <= self.max_bytes,
            "the bound holds: {total} > {}",
            self.max_bytes
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: u32) -> Key {
        Key::Blob(RepoId::new("r").unwrap(), BlobId::of(&n.to_le_bytes()))
    }

    fn blob(len: usize) -> Value {
        Value::Blob(Arc::new(vec![0; len]))
    }

    fn present(store: &MemoryStore, n: u32) -> bool {
        matches!(store.get(&key(n)), Lookup::Hit(_))
    }

    /// A store whose capacity is `n` entries of 1 KiB.
    fn store_of(n: usize) -> MemoryStore {
        MemoryStore::new(n * (1024 + OVERHEAD), Duration::from_secs(60))
    }

    #[test]
    fn the_oldest_goes_first_and_the_bound_holds() {
        let store = store_of(10);
        for n in 0..25 {
            assert!(store.put(key(n), blob(1024)));
            store.check_invariants();
        }
        assert_eq!(store.len(), 10);
        assert!(
            (0..15).all(|n| !present_peek(&store, n)),
            "the first fifteen were evicted"
        );
        assert!(
            (15..25).all(|n| present_peek(&store, n)),
            "the last ten remain"
        );
        let stats = store.stats();
        assert_eq!((stats.evictions, stats.entries), (15, 10));
        assert_eq!(stats.evicted_bytes as usize, 15 * (1024 + OVERHEAD));
    }

    /// Whether an entry is there, without counting as a use.
    fn present_peek(store: &MemoryStore, n: u32) -> bool {
        store.inner.lock().unwrap().map.contains_key(&key(n))
    }

    #[test]
    fn what_is_asked_for_again_survives_a_long_scan_of_things_asked_for_once() {
        let store = store_of(100);
        // A hot set of 20, each used twice.
        for n in 0..20 {
            store.put(key(n), blob(1024));
        }
        for n in 0..20 {
            assert!(present(&store, n));
        }
        // A scan of 1,000 objects wanted once each: ten times the store.
        for n in 1000..2000 {
            store.put(key(n), blob(1024));
        }
        store.check_invariants();
        let survivors = (0..20).filter(|n| present_peek(&store, *n)).count();
        assert_eq!(survivors, 20, "the hot set was not flushed by the scan");
        // A plain LRU would have kept none of them: show the contrast.
        let mut lru: std::collections::VecDeque<u32> = (0..20).collect();
        for n in 1000..2000 {
            lru.push_back(n);
            if lru.len() > 100 {
                lru.pop_front();
            }
        }
        assert_eq!((0..20).filter(|n| lru.contains(n)).count(), 0);
    }

    #[test]
    fn the_protected_segment_is_limited_and_overflow_gets_another_chance() {
        let store = store_of(100);
        // 95 objects each used twice: more than the protected share (80).
        for n in 0..95 {
            store.put(key(n), blob(1024));
            assert!(present(&store, n));
        }
        store.check_invariants();
        assert_eq!(store.len(), 95, "nothing was lost by the rebalancing");
        // New objects now push out probation first, which holds the demoted
        // oldest of the hot ones, not the freshest.
        for n in 1000..1010 {
            store.put(key(n), blob(1024));
        }
        store.check_invariants();
        assert!(
            present_peek(&store, 94),
            "the most recently used hot object remains"
        );
        assert!(
            !present_peek(&store, 0),
            "the oldest hot one was the one to go"
        );
    }

    #[test]
    fn objects_too_big_for_the_store_are_refused_and_counted() {
        let store = store_of(8);
        assert!(!store.put(key(1), blob(store.max_bytes())));
        assert!(!store.put(key(2), blob(store.max_bytes() / 4)));
        assert!(store.put(key(3), blob(store.max_bytes() / 4 - OVERHEAD - 1)));
        assert_eq!(store.stats().rejected, 2);
        store.check_invariants();
    }

    #[test]
    fn replacing_an_entry_keeps_the_accounting_right() {
        let store = store_of(10);
        store.put(key(1), blob(1024));
        let one = store.bytes();
        store.put(key(1), blob(2048));
        assert_eq!(store.len(), 1);
        assert_eq!(store.bytes(), one + 1024);
        store.put(key(1), blob(10));
        assert_eq!(store.bytes(), 10 + OVERHEAD);
        store.check_invariants();
    }

    #[test]
    fn notes_of_absence_are_cheap_expire_and_are_first_to_go() {
        let store = MemoryStore::new(20 * (1024 + OVERHEAD), Duration::from_millis(100));
        store.put_absent(key(1));
        assert!(matches!(store.get(&key(1)), Lookup::Absent));
        assert_eq!(store.bytes(), OVERHEAD);
        std::thread::sleep(Duration::from_millis(150));
        assert!(matches!(store.get(&key(1)), Lookup::Miss), "expired");
        assert!(store.is_empty(), "and removed");

        // Absence never earns protection, so it is the first thing to go.
        let store = store_of(10);
        store.put_absent(key(500));
        for _ in 0..3 {
            let _ = store.get(&key(500));
        }
        for n in 0..10 {
            store.put(key(n), blob(1024));
        }
        assert!(!matches!(store.get(&key(500)), Lookup::Absent));
        store.check_invariants();
    }

    #[test]
    fn the_bound_holds_under_any_sequence_and_from_many_threads() {
        let store = Arc::new(MemoryStore::new(200_000, Duration::from_millis(50)));
        let handles: Vec<_> = (0..8u32)
            .map(|t| {
                let store = Arc::clone(&store);
                std::thread::spawn(move || {
                    let mut state = u64::from(t) + 1;
                    for _ in 0..4000 {
                        state = state
                            .wrapping_mul(6364136223846793005)
                            .wrapping_add(1442695040888963407);
                        let n = ((state >> 33) % 400) as u32;
                        match (state >> 20) % 5 {
                            0 | 1 => {
                                store.put(key(n), blob(((state >> 40) % 9000) as usize));
                            }
                            2 => store.put_absent(key(n)),
                            _ => {
                                let _ = store.get(&key(n));
                            }
                        }
                        assert!(store.bytes() <= 200_000);
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        store.check_invariants();
    }
}
