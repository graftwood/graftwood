//! Fetching over several connections, with retries and shared requests
//! (task 5.3, ADR 0031).
//!
//! A [`SharedFetcher`] can be used from many threads at once. It keeps a
//! small pool of connections made on demand by a factory, up to a limit, and
//! gives three guarantees:
//!
//! * **Requests are coalesced.** If several threads want the same object at
//!   the same time, one asks the server and the others wait for its answer.
//! * **Failures that may pass are retried**, on a fresh connection, with
//!   growing pauses, up to a limit. Failures that will not pass (a missing
//!   object, bad data) are reported at once.
//! * **Work is resumable.** Each object is verified and stored in the cache as
//!   it arrives, so a job that fails or is interrupted keeps everything it
//!   finished, and running it again fetches only what is left.

use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use graftwood_core::{Blob, BlobId, ChangesetId, RepoId, RepoPath, Tree, TreeEntry, TreeId};
use graftwood_proto::FileEntry;

use crate::ClientError;
use crate::cache::DiskCache;
use crate::fetch::{FetchReport, ObjectSource, Selector};

type Result<T> = std::result::Result<T, ClientError>;

/// How hard to try before giving up on a transient failure.
#[derive(Clone, Copy, Debug)]
pub struct RetryPolicy {
    /// Tries per object, including the first.
    pub attempts: u32,
    pub first_pause: Duration,
    pub longest_pause: Duration,
}

impl Default for RetryPolicy {
    fn default() -> Self {
        Self {
            attempts: 5,
            first_pause: Duration::from_millis(100),
            longest_pause: Duration::from_secs(5),
        }
    }
}

impl RetryPolicy {
    fn pause(&self, attempt: u32) -> Duration {
        self.first_pause
            .saturating_mul(1 << attempt.min(16))
            .min(self.longest_pause)
    }
}

/// One request in flight that others may be waiting on.
struct Flight<T> {
    result: Mutex<Option<std::result::Result<T, String>>>,
    done: Condvar,
}

struct Pool<S> {
    idle: Vec<S>,
    /// Connections idle or in use.
    open: usize,
}

pub struct SharedFetcher<S, F> {
    factory: F,
    cache: Arc<DiskCache>,
    repo: RepoId,
    retry: RetryPolicy,
    max_connections: usize,
    pool: Mutex<Pool<S>>,
    pool_changed: Condvar,
    blobs: Mutex<HashMap<BlobId, Arc<Flight<Arc<Blob>>>>>,
    trees: Mutex<HashMap<TreeId, Arc<Flight<Arc<Tree>>>>>,
    report: Mutex<FetchReport>,
}

impl<S, F> SharedFetcher<S, F>
where
    S: ObjectSource + Send,
    F: Fn() -> Result<S> + Send + Sync,
{
    pub fn new(
        factory: F,
        cache: Arc<DiskCache>,
        repo: RepoId,
        max_connections: usize,
        retry: RetryPolicy,
    ) -> Self {
        Self {
            factory,
            cache,
            repo,
            retry,
            max_connections: max_connections.max(1),
            pool: Mutex::new(Pool {
                idle: Vec::new(),
                open: 0,
            }),
            pool_changed: Condvar::new(),
            blobs: Mutex::new(HashMap::new()),
            trees: Mutex::new(HashMap::new()),
            report: Mutex::new(FetchReport::default()),
        }
    }

    pub fn report(&self) -> FetchReport {
        *self.report.lock().unwrap()
    }

    /// Borrow a connection, making one if there is room, else waiting for one
    /// to come back.
    fn checkout(&self) -> Result<S> {
        let mut pool = self.pool.lock().unwrap();
        loop {
            if let Some(source) = pool.idle.pop() {
                return Ok(source);
            }
            if pool.open < self.max_connections {
                pool.open += 1;
                drop(pool);
                return (self.factory)().inspect_err(|_| {
                    self.pool.lock().unwrap().open -= 1;
                    self.pool_changed.notify_one();
                });
            }
            pool = self.pool_changed.wait(pool).unwrap();
        }
    }

    fn give_back(&self, source: S) {
        self.pool.lock().unwrap().idle.push(source);
        self.pool_changed.notify_one();
    }

    /// A connection that failed is not reused.
    fn discard(&self, source: S) {
        drop(source);
        self.pool.lock().unwrap().open -= 1;
        self.pool_changed.notify_one();
    }

    /// Run `request` on a connection, retrying transient failures on new ones.
    fn with_retries<T>(&self, mut request: impl FnMut(&mut S) -> Result<T>) -> Result<T> {
        let mut attempt = 0;
        loop {
            let outcome = match self.checkout() {
                Ok(mut source) => match request(&mut source) {
                    Ok(value) => {
                        self.give_back(source);
                        return Ok(value);
                    }
                    Err(err) if err.is_transient() => {
                        self.discard(source);
                        err
                    }
                    Err(err) => {
                        // The connection is fine, the request is not.
                        self.give_back(source);
                        return Err(err);
                    }
                },
                Err(err) if err.is_transient() => err,
                Err(err) => return Err(err),
            };
            attempt += 1;
            if attempt >= self.retry.attempts {
                return Err(outcome);
            }
            std::thread::sleep(self.retry.pause(attempt - 1));
        }
    }

    /// Run `fetch` once however many threads ask for `key` at once. The first
    /// to ask does the work, and the rest wait for its answer.
    fn coalesced<K: Copy + Eq + std::hash::Hash, T: Clone>(
        &self,
        flights: &Mutex<HashMap<K, Arc<Flight<T>>>>,
        key: K,
        fetch: impl FnOnce() -> Result<T>,
    ) -> Result<T> {
        let (flight, leader) = {
            let mut map = flights.lock().unwrap();
            match map.get(&key) {
                Some(existing) => (Arc::clone(existing), false),
                None => {
                    let flight = Arc::new(Flight {
                        result: Mutex::new(None),
                        done: Condvar::new(),
                    });
                    map.insert(key, Arc::clone(&flight));
                    (flight, true)
                }
            }
        };
        if leader {
            let outcome = fetch();
            *flight.result.lock().unwrap() = Some(match &outcome {
                Ok(value) => Ok(value.clone()),
                Err(err) => Err(err.to_string()),
            });
            flights.lock().unwrap().remove(&key);
            flight.done.notify_all();
            return outcome;
        }
        let mut result = flight.result.lock().unwrap();
        while result.is_none() {
            result = flight.done.wait(result).unwrap();
        }
        match result.as_ref().unwrap() {
            Ok(value) => Ok(value.clone()),
            Err(message) => Err(ClientError::Protocol(format!(
                "a shared request failed: {message}"
            ))),
        }
    }

    pub fn tree(&self, id: &TreeId) -> Result<Arc<Tree>> {
        if let Some(tree) = self.cache.get_tree(id) {
            self.report.lock().unwrap().trees_cached += 1;
            return Ok(Arc::new(tree));
        }
        self.coalesced(&self.trees, *id, || {
            // Another thread may have finished while this one was queueing.
            if let Some(tree) = self.cache.get_tree(id) {
                return Ok(Arc::new(tree));
            }
            let tree = self.with_retries(|s| {
                s.tree(&self.repo, id)?
                    .ok_or_else(|| ClientError::NotFound(format!("the server has no tree {id}")))
            })?;
            if tree.id() != *id {
                return Err(ClientError::Protocol(format!(
                    "the server sent a tree that is not {id}"
                )));
            }
            let _ = self.cache.put_tree(&tree);
            self.report.lock().unwrap().trees_fetched += 1;
            Ok(Arc::new(tree))
        })
    }

    pub fn blob(&self, id: &BlobId) -> Result<Arc<Blob>> {
        if let Some(blob) = self.cache.get_blob(id) {
            self.report.lock().unwrap().blobs_cached += 1;
            return Ok(Arc::new(blob));
        }
        self.coalesced(&self.blobs, *id, || {
            if let Some(blob) = self.cache.get_blob(id) {
                return Ok(Arc::new(blob));
            }
            let (frame, blob) = self.with_retries(|s| {
                s.blob(&self.repo, id)?
                    .ok_or_else(|| ClientError::NotFound(format!("the server has no blob {id}")))
            })?;
            let _ = self.cache.put_blob_frame(id, &frame);
            let mut report = self.report.lock().unwrap();
            report.blobs_fetched += 1;
            report.bytes_fetched += frame.len() as u64;
            Ok(Arc::new(blob))
        })
    }

    /// Run `work` over `items` on up to `threads` threads. Stops handing out
    /// work after the first failure and returns it once the running items
    /// finish.
    fn for_each<T: Sync>(
        &self,
        items: &[T],
        threads: usize,
        work: impl Fn(&T) -> Result<()> + Sync,
    ) -> Result<()> {
        let queue: Mutex<VecDeque<&T>> = Mutex::new(items.iter().collect());
        let failure: Mutex<Option<ClientError>> = Mutex::new(None);
        std::thread::scope(|scope| {
            for _ in 0..threads.clamp(1, items.len().max(1)) {
                scope.spawn(|| {
                    loop {
                        if failure.lock().unwrap().is_some() {
                            return;
                        }
                        let Some(item) = queue.lock().unwrap().pop_front() else {
                            return;
                        };
                        if let Err(err) = work(item) {
                            failure.lock().unwrap().get_or_insert(err);
                            return;
                        }
                    }
                });
            }
        });
        match failure.into_inner().unwrap() {
            Some(err) => Err(err),
            None => Ok(()),
        }
    }

    /// Make sure every blob is in the cache, fetching the missing ones over
    /// several connections. Blobs that are already cached cost nothing.
    pub fn fetch_blobs(&self, ids: &[BlobId], threads: usize) -> Result<()> {
        let missing: Vec<BlobId> = ids
            .iter()
            .filter(|id| !self.cache.contains_blob(id))
            .copied()
            .collect();
        self.for_each(&missing, threads, |id| self.blob(id).map(|_| ()))
    }

    /// The files wanted under `root`, fetching the trees a level at a time
    /// with each level's trees fetched in parallel.
    pub fn list_files(
        &self,
        root: &TreeId,
        selector: &(dyn Selector + Sync),
        threads: usize,
    ) -> Result<Vec<(RepoPath, FileEntry)>> {
        let mut files: Vec<(RepoPath, FileEntry)> = Vec::new();
        if !selector.wants_dir("") {
            return Ok(files);
        }
        let mut level: Vec<(String, TreeId)> = vec![(String::new(), *root)];
        while !level.is_empty() {
            let loaded: Mutex<Vec<(String, Arc<Tree>)>> = Mutex::new(Vec::new());
            self.for_each(&level, threads, |(prefix, id)| {
                let tree = self.tree(id)?;
                loaded.lock().unwrap().push((prefix.clone(), tree));
                Ok(())
            })?;
            let mut loaded = loaded.into_inner().unwrap();
            loaded.sort_by(|a, b| a.0.cmp(&b.0));
            let mut next = Vec::new();
            for (prefix, tree) in loaded {
                for (name, entry) in tree.iter() {
                    let path = format!("{prefix}{name}");
                    match entry {
                        TreeEntry::File { blob, mode } if selector.wants_file(&path) => {
                            let path = RepoPath::new(&path).map_err(|e| {
                                ClientError::Protocol(format!("bad path in a tree: {e}"))
                            })?;
                            files.push((
                                path,
                                FileEntry {
                                    blob: *blob,
                                    mode: *mode,
                                },
                            ));
                        }
                        TreeEntry::Dir(sub) if selector.wants_dir(&path) => {
                            next.push((format!("{path}/"), *sub))
                        }
                        _ => {}
                    }
                }
            }
            level = next;
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(files)
    }

    /// Everything wanted at `changeset`: its trees, then the blobs of the
    /// wanted files, using up to `threads` connections at a time.
    pub fn fetch_changeset(
        &self,
        changeset: &ChangesetId,
        selector: &(dyn Selector + Sync),
        threads: usize,
    ) -> Result<Vec<(RepoPath, FileEntry)>> {
        let root = self.with_retries(|s| {
            s.root_tree(&self.repo, changeset)?.ok_or_else(|| {
                ClientError::NotFound(format!("the server has no changeset {changeset}"))
            })
        })?;
        let files = self.list_files(&root, selector, threads)?;
        let blobs: Vec<BlobId> = files.iter().map(|(_, f)| f.blob).collect();
        self.fetch_blobs(&blobs, threads)?;
        Ok(files)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

    use super::*;
    use crate::fetch::All;
    use crate::fetch::tests::Mock;

    /// A repository shared by every connection made to it, with faults.
    struct World {
        mock: Mutex<Mock>,
        requests: AtomicU64,
        connections_made: AtomicUsize,
        live: AtomicUsize,
        peak_live: AtomicUsize,
        blob_requests: AtomicU64,
        /// Fail this many upcoming requests, as a dropped connection.
        fail_next: AtomicUsize,
        /// Fail every request after this many have been answered.
        outage_after: AtomicU64,
        /// How long each blob request takes.
        blob_delay: Mutex<Duration>,
    }

    struct Conn {
        world: Arc<World>,
    }

    impl Drop for Conn {
        fn drop(&mut self) {
            self.world.live.fetch_sub(1, Ordering::SeqCst);
        }
    }

    impl World {
        fn new(mock: Mock) -> Arc<Self> {
            Arc::new(Self {
                mock: Mutex::new(mock),
                requests: AtomicU64::new(0),
                connections_made: AtomicUsize::new(0),
                live: AtomicUsize::new(0),
                peak_live: AtomicUsize::new(0),
                blob_requests: AtomicU64::new(0),
                fail_next: AtomicUsize::new(0),
                outage_after: AtomicU64::new(u64::MAX),
                blob_delay: Mutex::new(Duration::ZERO),
            })
        }

        fn connect(self: &Arc<Self>) -> Result<Conn> {
            self.connections_made.fetch_add(1, Ordering::SeqCst);
            let live = self.live.fetch_add(1, Ordering::SeqCst) + 1;
            self.peak_live.fetch_max(live, Ordering::SeqCst);
            Ok(Conn {
                world: Arc::clone(self),
            })
        }
    }

    impl Conn {
        fn gate(&self) -> Result<()> {
            let n = self.world.requests.fetch_add(1, Ordering::SeqCst);
            if n >= self.world.outage_after.load(Ordering::SeqCst) {
                return Err(ClientError::Io(std::io::ErrorKind::ConnectionReset.into()));
            }
            if self
                .world
                .fail_next
                .try_update(Ordering::SeqCst, Ordering::SeqCst, |v| v.checked_sub(1))
                .is_ok()
            {
                return Err(ClientError::Closed);
            }
            Ok(())
        }
    }

    impl ObjectSource for Conn {
        fn root_tree(&mut self, r: &RepoId, c: &ChangesetId) -> Result<Option<TreeId>> {
            self.gate()?;
            self.world.mock.lock().unwrap().root_tree(r, c)
        }

        fn tree(&mut self, r: &RepoId, id: &TreeId) -> Result<Option<Tree>> {
            self.gate()?;
            self.world.mock.lock().unwrap().tree(r, id)
        }

        fn blob(&mut self, r: &RepoId, id: &BlobId) -> Result<Option<(Vec<u8>, Blob)>> {
            self.gate()?;
            self.world.blob_requests.fetch_add(1, Ordering::SeqCst);
            let delay = *self.world.blob_delay.lock().unwrap();
            std::thread::sleep(delay);
            self.world.mock.lock().unwrap().blob(r, id)
        }
    }

    fn quick() -> RetryPolicy {
        RetryPolicy {
            attempts: 4,
            first_pause: Duration::from_millis(1),
            longest_pause: Duration::from_millis(5),
        }
    }

    fn repo() -> RepoId {
        RepoId::new("parallel").unwrap()
    }

    fn many_files(n: usize) -> Vec<(String, String)> {
        (0..n)
            .map(|i| {
                (
                    format!("dir{}/file{i}.txt", i % 5),
                    format!("content number {i}"),
                )
            })
            .collect()
    }

    fn setup(n: usize) -> (Arc<World>, ChangesetId) {
        let mut mock = Mock::default();
        let owned = many_files(n);
        let files: Vec<(&str, &str)> = owned
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let changeset = mock.add(1, &files);
        (World::new(mock), changeset)
    }

    fn fetcher(
        world: Arc<World>,
        cache: Arc<DiskCache>,
        max: usize,
    ) -> SharedFetcher<Conn, impl Fn() -> Result<Conn> + Send + Sync> {
        SharedFetcher::new(move || world.connect(), cache, repo(), max, quick())
    }

    #[test]
    fn many_files_are_fetched_over_several_connections() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(DiskCache::open(dir.path(), 1 << 22).unwrap());
        let (world, v1) = setup(60);
        *world.blob_delay.lock().unwrap() = Duration::from_millis(5);
        let f = fetcher(Arc::clone(&world), Arc::clone(&cache), 4);
        let files = f.fetch_changeset(&v1, &All, 4).unwrap();
        assert_eq!(files.len(), 60);
        assert!(files.windows(2).all(|w| w[0].0 < w[1].0), "sorted");
        assert!(files.iter().all(|(_, e)| cache.contains_blob(&e.blob)));
        let peak = world.peak_live.load(Ordering::SeqCst);
        assert!((2..=4).contains(&peak), "used {peak} connections");
        assert_eq!(world.blob_requests.load(Ordering::SeqCst), 60);
    }

    #[test]
    fn simultaneous_requests_for_one_object_make_one_request() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(DiskCache::open(dir.path(), 1 << 22).unwrap());
        let (world, v1) = setup(3);
        *world.blob_delay.lock().unwrap() = Duration::from_millis(150);
        let f = Arc::new(fetcher(Arc::clone(&world), cache, 8));
        let blob = {
            let m = world.mock.lock().unwrap();
            *m.blobs.keys().next().unwrap()
        };
        let _ = v1;
        let handles: Vec<_> = (0..12)
            .map(|_| {
                let f = Arc::clone(&f);
                std::thread::spawn(move || f.blob(&blob).unwrap().id())
            })
            .collect();
        for h in handles {
            assert_eq!(h.join().unwrap(), blob);
        }
        assert_eq!(
            world.blob_requests.load(Ordering::SeqCst),
            1,
            "twelve askers, one request"
        );
    }

    #[test]
    fn the_connection_limit_is_respected() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(DiskCache::open(dir.path(), 1 << 22).unwrap());
        let (world, v1) = setup(40);
        *world.blob_delay.lock().unwrap() = Duration::from_millis(3);
        // More threads than connections: they queue for one.
        let f = fetcher(Arc::clone(&world), cache, 2);
        f.fetch_changeset(&v1, &All, 16).unwrap();
        assert!(world.peak_live.load(Ordering::SeqCst) <= 2);
    }

    #[test]
    fn dropped_connections_are_replaced_and_the_work_still_completes() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(DiskCache::open(dir.path(), 1 << 22).unwrap());
        let (world, v1) = setup(20);
        world.fail_next.store(3, Ordering::SeqCst);
        let f = fetcher(Arc::clone(&world), cache, 2);
        let files = f.fetch_changeset(&v1, &All, 2).unwrap();
        assert_eq!(files.len(), 20);
        assert!(
            world.connections_made.load(Ordering::SeqCst) > 2,
            "failed connections were replaced"
        );
    }

    #[test]
    fn an_outage_gives_up_after_the_limit_and_a_missing_object_is_not_retried() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(DiskCache::open(dir.path(), 1 << 22).unwrap());
        let (world, v1) = setup(5);
        world.outage_after.store(0, Ordering::SeqCst);
        let f = fetcher(Arc::clone(&world), Arc::clone(&cache), 2);
        let started = std::time::Instant::now();
        let err = f.fetch_changeset(&v1, &All, 2).unwrap_err();
        assert!(err.is_transient(), "{err}");
        assert!(started.elapsed() < Duration::from_secs(2));
        assert_eq!(
            world.requests.load(Ordering::SeqCst),
            4,
            "four attempts, then it stops"
        );

        // A missing object fails at once, without retries.
        let (world, _) = setup(1);
        world.mock.lock().unwrap().blobs.clear();
        let id = *world.mock.lock().unwrap().trees.keys().next().unwrap();
        let _ = id;
        let f = fetcher(Arc::clone(&world), cache, 2);
        let blob = BlobId::of(b"nothing here");
        let err = f.blob(&blob).unwrap_err();
        assert!(matches!(err, ClientError::NotFound(_)), "{err}");
        assert_eq!(world.requests.load(Ordering::SeqCst), 1);
    }

    #[test]
    fn a_failed_job_keeps_its_progress_and_the_next_run_fetches_only_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(DiskCache::open(dir.path(), 1 << 22).unwrap());
        let (world, v1) = setup(40);
        // The server dies after answering 25 requests.
        world.outage_after.store(25, Ordering::SeqCst);
        let first = fetcher(Arc::clone(&world), Arc::clone(&cache), 1);
        assert!(first.fetch_changeset(&v1, &All, 1).is_err());
        let kept = cache.stats().entries;
        assert!(kept >= 15, "kept {kept} objects");

        // It comes back. A second run asks only for what is missing.
        world.outage_after.store(u64::MAX, Ordering::SeqCst);
        let before = world.requests.load(Ordering::SeqCst);
        let second = fetcher(Arc::clone(&world), Arc::clone(&cache), 1);
        let files = second.fetch_changeset(&v1, &All, 1).unwrap();
        assert_eq!(files.len(), 40);
        let asked = world.requests.load(Ordering::SeqCst) - before;
        let total_objects = 1 + 6 + 40; // root lookup, 6 trees, 40 blobs
        assert_eq!(
            asked + kept,
            total_objects as u64,
            "each object is fetched once across both runs (the root lookup is repeated): asked {asked}, kept {kept}"
        );
    }

    #[test]
    fn the_result_is_right_whatever_fails_along_the_way() {
        // A repeatable pseudo-random pattern of failures, many times over.
        for seed in 1..=12u64 {
            let dir = tempfile::tempdir().unwrap();
            let cache = Arc::new(DiskCache::open(dir.path(), 1 << 22).unwrap());
            let (world, v1) = setup(25);
            let flaky = Arc::new(AtomicBool::new(true));
            let w = Arc::clone(&world);
            let flag = Arc::clone(&flaky);
            let counter = Arc::new(AtomicU64::new(seed));
            let policy = RetryPolicy {
                attempts: 12,
                first_pause: Duration::from_millis(1),
                longest_pause: Duration::from_millis(2),
            };
            let f = SharedFetcher::new(
                {
                    let w = Arc::clone(&w);
                    move || {
                        // Every few requests a connection fails.
                        if flag.load(Ordering::SeqCst)
                            && counter.fetch_add(1, Ordering::SeqCst) % 5 == 0
                        {
                            w.fail_next.fetch_add(1, Ordering::SeqCst);
                        }
                        w.connect()
                    }
                },
                Arc::clone(&cache),
                repo(),
                3,
                policy,
            );
            let files = f.fetch_changeset(&v1, &All, 3).unwrap();
            assert_eq!(files.len(), 25, "seed {seed}");
            for (_, e) in &files {
                assert_eq!(cache.get_blob(&e.blob).unwrap().id(), e.blob, "seed {seed}");
            }
        }
    }

    #[test]
    fn a_selector_limits_parallel_fetching_too() {
        struct OnlyDir(&'static str);
        impl Selector for OnlyDir {
            fn wants_dir(&self, p: &str) -> bool {
                p.is_empty() || p == self.0
            }
            fn wants_file(&self, p: &str) -> bool {
                p.starts_with(&format!("{}/", self.0))
            }
        }
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(DiskCache::open(dir.path(), 1 << 22).unwrap());
        let (world, v1) = setup(50);
        let f = fetcher(Arc::clone(&world), cache, 3);
        let files = f.fetch_changeset(&v1, &OnlyDir("dir2"), 3).unwrap();
        assert_eq!(files.len(), 10);
        assert_eq!(world.blob_requests.load(Ordering::SeqCst), 10);
    }
}
