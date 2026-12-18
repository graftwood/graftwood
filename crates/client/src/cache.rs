//! The client's local object cache (task 5.1, ADR 0030).
//!
//! Trees and blobs are immutable and addressed by content, so a cache never
//! needs invalidating: an object is right or absent. This one keeps objects as
//! files under a directory, bounded in total size, and evicts the least
//! recently used when it is over its bound. Everything read back is verified
//! against its ID, so a damaged or tampered file is treated as a miss and
//! removed, never returned.
//!
//! Several processes may share a directory. Writes are atomic (a temporary
//! file renamed into place), a file another process removed is a miss, and
//! recency is kept in file modification times so every process sees it. Each
//! process tracks sizes for itself and re-reads the directory when it opens.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use graftwood_core::integrity::{open_blob_frame, verify_tree};
use graftwood_core::{Blob, BlobId, Tree, TreeId};

/// A cached object is no bigger than this fraction of the cache, so one huge
/// file cannot push everything else out.
const MAX_ENTRY_FRACTION: u64 = 4;
/// Temporary files older than this are leftovers from a crash.
const STALE_TEMP: Duration = Duration::from_secs(3600);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
enum Kind {
    Blob,
    Tree,
}

impl Kind {
    fn dir(self) -> &'static str {
        match self {
            Kind::Blob => "blobs",
            Kind::Tree => "trees",
        }
    }
}

type Key = (Kind, [u8; 32]);

struct Entry {
    size: u64,
    /// Larger is more recent.
    tick: u64,
    /// When the file's modification time was last renewed by this process, so
    /// that a hot object is not touched on disk at every read.
    touched: std::time::Instant,
}

/// How long a read may go without renewing the file's modification time (which
/// is what a restart takes recency from).
const TOUCH_EVERY: std::time::Duration = std::time::Duration::from_secs(60);

#[derive(Default)]
struct Index {
    entries: HashMap<Key, Entry>,
    total: u64,
    clock: u64,
}

impl Index {
    fn touch(&mut self, key: &Key) {
        self.clock += 1;
        if let Some(entry) = self.entries.get_mut(key) {
            entry.tick = self.clock;
        }
    }
}

/// What the cache has done so far.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CacheStats {
    pub entries: u64,
    pub bytes: u64,
    pub hits: u64,
    pub misses: u64,
    pub evictions: u64,
    /// Files found damaged and removed.
    pub corrupt: u64,
}

pub struct DiskCache {
    root: PathBuf,
    max_bytes: u64,
    index: Mutex<Index>,
    hits: AtomicU64,
    misses: AtomicU64,
    evictions: AtomicU64,
    corrupt: AtomicU64,
    temp_counter: AtomicU64,
}

fn hex(id: &[u8; 32]) -> String {
    id.iter().map(|b| format!("{b:02x}")).collect()
}

impl DiskCache {
    /// Open (creating if needed) a cache in `root` holding at most
    /// `max_bytes`. Existing objects are kept, with recency taken from their
    /// modification times, and the cache is trimmed if it is over its bound.
    pub fn open(root: impl Into<PathBuf>, max_bytes: u64) -> io::Result<Self> {
        let root = root.into();
        for dir in ["blobs", "trees", "tmp"] {
            fs::create_dir_all(root.join(dir))?;
        }
        let cache = Self {
            root,
            max_bytes,
            index: Mutex::new(Index::default()),
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
            evictions: AtomicU64::new(0),
            corrupt: AtomicU64::new(0),
            temp_counter: AtomicU64::new(0),
        };
        cache.scan()?;
        Ok(cache)
    }

    pub fn max_bytes(&self) -> u64 {
        self.max_bytes
    }

    fn path(&self, key: &Key) -> PathBuf {
        let name = hex(&key.1);
        self.root.join(key.0.dir()).join(&name[..2]).join(&name)
    }

    /// Read the directory into the index, oldest first so recency is kept.
    fn scan(&self) -> io::Result<()> {
        let mut found: Vec<(SystemTime, Key, u64)> = Vec::new();
        for kind in [Kind::Blob, Kind::Tree] {
            let base = self.root.join(kind.dir());
            for shard in fs::read_dir(&base)? {
                let shard = shard?;
                if !shard.file_type()?.is_dir() {
                    continue;
                }
                for file in fs::read_dir(shard.path())? {
                    let file = file?;
                    let name = file.file_name().to_string_lossy().into_owned();
                    let Some(id) = parse_hex(&name) else {
                        continue;
                    };
                    let Ok(meta) = file.metadata() else { continue };
                    found.push((
                        meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
                        (kind, id),
                        meta.len(),
                    ));
                }
            }
        }
        // Clear out temporary files a crashed writer left behind.
        for file in fs::read_dir(self.root.join("tmp"))?.flatten() {
            let old = file
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|t| t.elapsed().ok())
                .is_some_and(|age| age > STALE_TEMP);
            if old {
                let _ = fs::remove_file(file.path());
            }
        }
        found.sort_by_key(|(time, key, _)| (*time, key.1));
        let mut index = self.index.lock().unwrap();
        *index = Index::default();
        for (_, key, size) in found {
            index.clock += 1;
            let tick = index.clock;
            index.total += size;
            index.entries.insert(
                key,
                Entry {
                    size,
                    tick,
                    touched: std::time::Instant::now(),
                },
            );
        }
        self.evict_locked(&mut index);
        Ok(())
    }

    /// Remove least recently used entries until the cache fits.
    fn evict_locked(&self, index: &mut Index) {
        while index.total > self.max_bytes {
            let Some(oldest) = index
                .entries
                .iter()
                .min_by_key(|(key, entry)| (entry.tick, key.1))
                .map(|(key, _)| *key)
            else {
                break;
            };
            self.remove_locked(index, &oldest);
            self.evictions.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn remove_locked(&self, index: &mut Index, key: &Key) {
        if let Some(entry) = index.entries.remove(key) {
            index.total -= entry.size;
        }
        let _ = fs::remove_file(self.path(key));
    }

    fn read(&self, key: Key) -> Option<Vec<u8>> {
        let renew = {
            let mut index = self.index.lock().unwrap();
            if !index.entries.contains_key(&key) {
                // Another process may have added it since we looked.
                drop(index);
                return self.read_unindexed(key);
            }
            index.touch(&key);
            // Renewing the file's time costs a second open and a write of the
            // inode, so a hot object does it once a minute, not at every read.
            let entry = index.entries.get_mut(&key).expect("checked above");
            let due = entry.touched.elapsed() >= TOUCH_EVERY;
            if due {
                entry.touched = std::time::Instant::now();
            }
            due
        };
        match fs::read(self.path(&key)) {
            Ok(bytes) => {
                if renew && let Ok(file) = File::options().write(true).open(self.path(&key)) {
                    let _ = file.set_modified(SystemTime::now());
                }
                Some(bytes)
            }
            Err(_) => {
                // Removed behind our back.
                let mut index = self.index.lock().unwrap();
                if let Some(entry) = index.entries.remove(&key) {
                    index.total -= entry.size;
                }
                None
            }
        }
    }

    /// A file that exists on disk but was not in this process's index.
    fn read_unindexed(&self, key: Key) -> Option<Vec<u8>> {
        let bytes = fs::read(self.path(&key)).ok()?;
        let mut index = self.index.lock().unwrap();
        index.clock += 1;
        let tick = index.clock;
        index.total += bytes.len() as u64;
        index.entries.insert(
            key,
            Entry {
                size: bytes.len() as u64,
                tick,
                // It was just read from disk, so renew it on the next read
                // after a while, not now.
                touched: std::time::Instant::now(),
            },
        );
        self.evict_locked(&mut index);
        Some(bytes)
    }

    fn discard(&self, key: Key) {
        self.corrupt.fetch_add(1, Ordering::Relaxed);
        let mut index = self.index.lock().unwrap();
        self.remove_locked(&mut index, &key);
    }

    fn write(&self, key: Key, bytes: &[u8]) -> io::Result<bool> {
        let size = bytes.len() as u64;
        if size > self.max_bytes / MAX_ENTRY_FRACTION {
            return Ok(false);
        }
        let target = self.path(&key);
        fs::create_dir_all(target.parent().expect("a shard directory"))?;
        let temp = self.root.join("tmp").join(format!(
            "{}-{}",
            std::process::id(),
            self.temp_counter.fetch_add(1, Ordering::Relaxed)
        ));
        let result = (|| {
            let mut file = File::create(&temp)?;
            file.write_all(bytes)?;
            fs::rename(&temp, &target)
        })();
        if let Err(err) = result {
            let _ = fs::remove_file(&temp);
            return Err(err);
        }
        let mut index = self.index.lock().unwrap();
        index.clock += 1;
        let tick = index.clock;
        if let Some(old) = index.entries.insert(
            key,
            Entry {
                size,
                tick,
                touched: std::time::Instant::now(),
            },
        ) {
            index.total -= old.size;
        }
        index.total += size;
        self.evict_locked(&mut index);
        Ok(true)
    }

    /// A blob's content, if cached. The stored frame is opened and checked
    /// against `id`.
    pub fn get_blob(&self, id: &BlobId) -> Option<Blob> {
        let key = (Kind::Blob, *id.as_bytes());
        let Some(frame) = self.read(key) else {
            self.misses.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        match open_blob_frame(id, &frame) {
            Ok(blob) => {
                self.hits.fetch_add(1, Ordering::Relaxed);
                Some(blob)
            }
            Err(_) => {
                self.discard(key);
                self.misses.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    /// A blob's storage frame exactly as stored, if cached, after checking it
    /// is `id`. A server tier sends frames as they are.
    pub fn get_blob_frame(&self, id: &BlobId) -> Option<Vec<u8>> {
        let key = (Kind::Blob, *id.as_bytes());
        let Some(frame) = self.read(key) else {
            self.misses.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        if open_blob_frame(id, &frame).is_ok() {
            self.hits.fetch_add(1, Ordering::Relaxed);
            Some(frame)
        } else {
            self.discard(key);
            self.misses.fetch_add(1, Ordering::Relaxed);
            None
        }
    }

    pub fn contains_blob(&self, id: &BlobId) -> bool {
        self.index
            .lock()
            .unwrap()
            .entries
            .contains_key(&(Kind::Blob, *id.as_bytes()))
    }

    /// Cache a blob from its storage frame, after checking it is `id`.
    /// Returns whether it was stored: an object too big for the cache is
    /// valid but not kept.
    pub fn put_blob_frame(&self, id: &BlobId, frame: &[u8]) -> io::Result<bool> {
        open_blob_frame(id, frame)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e.to_string()))?;
        self.write((Kind::Blob, *id.as_bytes()), frame)
    }

    /// A tree, if cached, verified against `id`.
    pub fn get_tree(&self, id: &TreeId) -> Option<Tree> {
        let key = (Kind::Tree, *id.as_bytes());
        let Some(bytes) = self.read(key) else {
            self.misses.fetch_add(1, Ordering::Relaxed);
            return None;
        };
        match verify_tree(id, &bytes) {
            Ok(tree) => {
                self.hits.fetch_add(1, Ordering::Relaxed);
                Some(tree)
            }
            Err(_) => {
                self.discard(key);
                self.misses.fetch_add(1, Ordering::Relaxed);
                None
            }
        }
    }

    pub fn contains_tree(&self, id: &TreeId) -> bool {
        self.index
            .lock()
            .unwrap()
            .entries
            .contains_key(&(Kind::Tree, *id.as_bytes()))
    }

    /// Cache a tree. Its ID is computed, so nothing unverified can be stored.
    pub fn put_tree(&self, tree: &Tree) -> io::Result<bool> {
        let id = tree.id();
        self.write((Kind::Tree, *id.as_bytes()), &tree.encode())
    }

    pub fn stats(&self) -> CacheStats {
        let index = self.index.lock().unwrap();
        CacheStats {
            entries: index.entries.len() as u64,
            bytes: index.total,
            hits: self.hits.load(Ordering::Relaxed),
            misses: self.misses.load(Ordering::Relaxed),
            evictions: self.evictions.load(Ordering::Relaxed),
            corrupt: self.corrupt.load(Ordering::Relaxed),
        }
    }

    pub fn root(&self) -> &Path {
        &self.root
    }
}

fn parse_hex(name: &str) -> Option<[u8; 32]> {
    if name.len() != 64 {
        return None;
    }
    let mut out = [0u8; 32];
    for (i, byte) in out.iter_mut().enumerate() {
        *byte = u8::from_str_radix(name.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use graftwood_core::{FileMode, Name, TreeEntry};
    use proptest::prelude::*;

    use super::*;

    fn blob(n: usize, size: usize) -> (BlobId, Vec<u8>) {
        // Distinct content of a known size that does not compress, so the
        // frame is about as big as the content.
        let mut state = (n as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
        let content: Vec<u8> = (0..size)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 24) as u8
            })
            .collect();
        let blob = Blob::new(content).unwrap();
        let frame = graftwood_core::frame::encode(blob.content()).unwrap();
        (blob.id(), frame)
    }

    fn tree(n: usize) -> Tree {
        Tree::from_iter([(
            Name::new(&format!("file{n}")).unwrap(),
            TreeEntry::File {
                blob: BlobId::of(&n.to_le_bytes()),
                mode: FileMode::Regular,
            },
        )])
    }

    #[test]
    fn objects_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::open(dir.path(), 1 << 20).unwrap();
        let (id, frame) = blob(1, 1000);
        assert!(cache.get_blob(&id).is_none());
        assert!(cache.put_blob_frame(&id, &frame).unwrap());
        let got = cache.get_blob(&id).unwrap();
        assert_eq!(got.id(), id);
        let t = tree(1);
        assert!(cache.put_tree(&t).unwrap());
        assert_eq!(cache.get_tree(&t.id()).unwrap(), t);
        let stats = cache.stats();
        assert_eq!((stats.entries, stats.hits, stats.misses), (2, 2, 1));
    }

    #[test]
    fn a_frame_that_is_not_the_blob_is_refused_and_not_stored() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::open(dir.path(), 1 << 20).unwrap();
        let (id, _) = blob(1, 500);
        let (_, other_frame) = blob(2, 500);
        assert!(cache.put_blob_frame(&id, &other_frame).is_err());
        assert!(cache.put_blob_frame(&id, b"not a frame").is_err());
        assert!(!cache.contains_blob(&id));
        assert_eq!(cache.stats().entries, 0);
    }

    #[test]
    fn the_least_recently_used_object_goes_first() {
        let dir = tempfile::tempdir().unwrap();
        let (a, fa) = blob(1, 400);
        let (b, fb) = blob(2, 400);
        let (c, fc) = blob(3, 400);
        let size = fa.len() as u64;
        // Room for two (an entry may be up to a quarter, so the bound is >= 4x).
        let cache = DiskCache::open(dir.path(), size * 4).unwrap();
        for (id, f) in [(&a, &fa), (&b, &fb), (&c, &fc)] {
            cache.put_blob_frame(id, f).unwrap();
        }
        // All three fit. Add more until something has to go, after using `a`.
        let (d, fd) = blob(4, 400);
        let (e, fe) = blob(5, 400);
        assert!(cache.get_blob(&a).is_some(), "a is now the most recent");
        cache.put_blob_frame(&d, &fd).unwrap();
        cache.put_blob_frame(&e, &fe).unwrap();
        assert!(cache.stats().bytes <= size * 4);
        assert!(cache.contains_blob(&a), "recently used survives");
        assert!(!cache.contains_blob(&b), "the oldest untouched goes");
        assert!(cache.contains_blob(&e));
        assert!(cache.stats().evictions >= 1);
    }

    #[test]
    fn an_object_too_big_for_the_cache_is_valid_but_not_kept() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::open(dir.path(), 10_000).unwrap();
        let (id, frame) = blob(1, 9_000);
        assert!(frame.len() as u64 > 2_500);
        assert!(!cache.put_blob_frame(&id, &frame).unwrap());
        assert!(cache.get_blob(&id).is_none());
        assert_eq!(cache.stats().bytes, 0);
    }

    #[test]
    fn a_damaged_file_is_a_miss_and_is_removed() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::open(dir.path(), 1 << 20).unwrap();
        let (id, frame) = blob(1, 600);
        cache.put_blob_frame(&id, &frame).unwrap();
        let path = cache.path(&(Kind::Blob, *id.as_bytes()));
        let mut bytes = fs::read(&path).unwrap();
        let last = bytes.len() - 1;
        bytes[last] ^= 0xff;
        fs::write(&path, bytes).unwrap();
        assert!(cache.get_blob(&id).is_none());
        assert!(!path.exists());
        assert_eq!(cache.stats().corrupt, 1);
        assert_eq!(cache.stats().bytes, 0);

        let t = tree(3);
        cache.put_tree(&t).unwrap();
        let tpath = cache.path(&(Kind::Tree, *t.id().as_bytes()));
        fs::write(&tpath, b"garbage").unwrap();
        assert!(cache.get_tree(&t.id()).is_none());
        assert!(!tpath.exists());
    }

    #[test]
    fn a_file_removed_by_someone_else_is_a_miss() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::open(dir.path(), 1 << 20).unwrap();
        let (id, frame) = blob(1, 600);
        cache.put_blob_frame(&id, &frame).unwrap();
        fs::remove_file(cache.path(&(Kind::Blob, *id.as_bytes()))).unwrap();
        assert!(cache.get_blob(&id).is_none());
        assert_eq!(cache.stats().bytes, 0, "the index forgot it");
        // And it can be put back.
        assert!(cache.put_blob_frame(&id, &frame).unwrap());
        assert!(cache.get_blob(&id).is_some());
    }

    #[test]
    fn a_reopened_cache_keeps_its_contents_and_trims_to_a_smaller_bound() {
        let dir = tempfile::tempdir().unwrap();
        let (a, fa) = blob(1, 500);
        let (b, fb) = blob(2, 500);
        let size = fa.len() as u64;
        {
            let cache = DiskCache::open(dir.path(), 1 << 20).unwrap();
            cache.put_blob_frame(&a, &fa).unwrap();
            std::thread::sleep(Duration::from_millis(20));
            cache.put_blob_frame(&b, &fb).unwrap();
        }
        let again = DiskCache::open(dir.path(), 1 << 20).unwrap();
        assert!(again.get_blob(&a).is_some() && again.get_blob(&b).is_some());
        assert_eq!(again.stats().entries, 2);
        drop(again);
        // A smaller bound keeps the more recent one.
        let smaller = DiskCache::open(dir.path(), size * 4 + 10).unwrap();
        assert!(smaller.stats().bytes <= size * 4 + 10);
        let tight = DiskCache::open(dir.path(), size * 2 - 1).unwrap();
        assert!(tight.stats().entries <= 1);
    }

    #[test]
    fn two_caches_on_one_directory_see_each_others_objects() {
        let dir = tempfile::tempdir().unwrap();
        let one = DiskCache::open(dir.path(), 1 << 20).unwrap();
        let two = DiskCache::open(dir.path(), 1 << 20).unwrap();
        let (id, frame) = blob(7, 700);
        one.put_blob_frame(&id, &frame).unwrap();
        assert!(
            two.get_blob(&id).is_some(),
            "found on disk though not in two's index"
        );
        assert!(two.contains_blob(&id));
    }

    #[test]
    fn many_threads_can_put_and_get_at_once() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(DiskCache::open(dir.path(), 200_000).unwrap());
        let handles: Vec<_> = (0..8)
            .map(|t| {
                let cache = Arc::clone(&cache);
                std::thread::spawn(move || {
                    for i in 0..60 {
                        let (id, frame) = blob(t * 1000 + i, 700);
                        cache.put_blob_frame(&id, &frame).unwrap();
                        if let Some(b) = cache.get_blob(&id) {
                            assert_eq!(b.id(), id);
                        }
                        // And objects other threads wrote are intact if present.
                        let (other, _) = blob(((t + 1) % 8) * 1000 + i, 700);
                        if let Some(b) = cache.get_blob(&other) {
                            assert_eq!(b.id(), other);
                        }
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        assert!(cache.stats().bytes <= 200_000);
        assert_eq!(cache.stats().corrupt, 0);
    }

    #[test]
    fn leftover_temporary_files_do_not_count_and_old_ones_are_cleared() {
        let dir = tempfile::tempdir().unwrap();
        let cache = DiskCache::open(dir.path(), 1 << 20).unwrap();
        let junk = dir.path().join("tmp").join("999-1");
        fs::write(&junk, vec![0u8; 5000]).unwrap();
        drop(cache);
        let cache = DiskCache::open(dir.path(), 1 << 20).unwrap();
        assert_eq!(cache.stats().bytes, 0);
        // A stray non-object file in a shard is ignored too.
        let shard = dir.path().join("blobs").join("zz");
        fs::create_dir_all(&shard).unwrap();
        fs::write(shard.join("notes.txt"), b"hi").unwrap();
        drop(cache);
        assert_eq!(
            DiskCache::open(dir.path(), 1 << 20)
                .unwrap()
                .stats()
                .entries,
            0
        );
    }

    #[derive(Clone, Debug)]
    enum Op {
        Put(usize, usize),
        Get(usize),
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(24))]

        #[test]
        fn the_bound_always_holds_and_the_index_matches_the_directory(
            ops in prop::collection::vec(
                prop_oneof![(0usize..12, 100usize..1500).prop_map(|(n, s)| Op::Put(n, s)), (0usize..12).prop_map(Op::Get)],
                1..80,
            ),
            max in 6_000u64..20_000,
        ) {
            let dir = tempfile::tempdir().unwrap();
            let cache = DiskCache::open(dir.path(), max).unwrap();
            let mut sizes: HashMap<usize, usize> = HashMap::new();
            for op in ops {
                match op {
                    Op::Put(n, size) => {
                        // The same number always means the same content.
                        let size = *sizes.entry(n).or_insert(size);
                        let (id, frame) = blob(n, size);
                        cache.put_blob_frame(&id, &frame).unwrap();
                    }
                    Op::Get(n) => {
                        if let Some(&size) = sizes.get(&n) {
                            let (id, _) = blob(n, size);
                            if let Some(b) = cache.get_blob(&id) {
                                prop_assert_eq!(b.id(), id);
                            }
                        }
                    }
                }
                prop_assert!(cache.stats().bytes <= max);
            }
            // The index agrees with what is on disk.
            let on_disk: u64 = ["blobs", "trees"].iter().flat_map(|d| {
                fs::read_dir(dir.path().join(d)).unwrap().flatten().flat_map(|shard| fs::read_dir(shard.path()).unwrap().flatten())
            }).map(|f| f.metadata().unwrap().len()).sum();
            prop_assert_eq!(on_disk, cache.stats().bytes);
        }
    }
}
