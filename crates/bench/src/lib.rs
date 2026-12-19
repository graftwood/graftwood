//! A load generator and benchmarks for the scale targets (task 8.9, ADR 0061).
//!
//! The design target (from the Scion write-up, `CLAUDE.md`) is about 30,000
//! merged changes a day, about 25 million CI checkouts a day, and a cache hit
//! rate above 99% at every tier. The benchmarks build the real thing in this
//! process, over loopback with durable stores: a server on SQLite and a blob
//! directory, a cache, and a daemon with its disk store, and drive it as
//! clients do:
//!
//! - [`merge_rate`]: concurrent writers each upload, create and land
//!   changesets on `main`, and the report says how many landed per second,
//!   how long each took, and how many had to be rebased or retried;
//! - [`checkout`]: complete checkouts through the daemon, one at a time for
//!   latency (cold, then warm) and many at once for throughput;
//! - [`hit_rate`]: what share of the object requests the daemon and the cache
//!   answered without asking above, over a CI-like run of checkouts.
//!
//! Every number is compared with the target it is for. They run on one
//! machine, so they show headroom and regressions, not what a deployment
//! will do; `docs/benchmarks.md` says how to read them.

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use graftwood_client::cache::DiskCache;
use graftwood_client::config::ServerAddr;
use graftwood_client::fetch::Remote;
use graftwood_client::parallel::{FETCH_THREADS, RetryPolicy, SharedFetcher};
use graftwood_client::workcopy::{SparseSelector, checkout as materialize};
use graftwood_client::{Client, Options};
use graftwood_core::{Change, ChangesetId, FileMode, RefName, RepoId, RepoPath};
use graftwood_net::{AllowAll, Handler, Listener, NetConfig, serve};
use graftwood_proto::{LandOutcome, NewChangeset};
use graftwood_server::Server;
use graftwood_server::blame::Blame;
use graftwood_server::path_history::PathIndex;
use graftwood_server::skiplist::Skips;
use graftwood_store::{FsBlobStore, SqliteStore};
use graftwood_tier::disk::DiskStore;
use graftwood_tier::metrics::{Metered, Prom};
use graftwood_tier::store::MemoryStore;
use graftwood_tier::{CachingReader, ClientUpstream, ReadHandler, Role, UpstreamConfig};
use serde_json::{Value, json};
use tokio::sync::oneshot;

/// The design targets the results are compared with.
pub mod targets {
    /// Merged changes a day, Scion in September 2026.
    pub const MERGES_PER_DAY: f64 = 30_000.0;
    /// CI checkouts a day.
    pub const CHECKOUTS_PER_DAY: f64 = 25_000_000.0;
    /// The share of object requests a tier answers itself.
    pub const HIT_RATE: f64 = 0.99;
    pub const SECONDS_PER_DAY: f64 = 86_400.0;

    pub fn merges_per_second() -> f64 {
        MERGES_PER_DAY / SECONDS_PER_DAY
    }

    pub fn checkouts_per_second() -> f64 {
        CHECKOUTS_PER_DAY / SECONDS_PER_DAY
    }
}

pub mod compare;

pub fn repo() -> RepoId {
    RepoId::new("bench").unwrap()
}

pub(crate) fn main_ref() -> RefName {
    RefName::new("main").unwrap()
}

/// A tier on its own thread, stopped when dropped.
pub(crate) struct Node {
    pub(crate) addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Node {
    pub(crate) fn start<H: Handler>(role: Role, handler: Arc<H>) -> Self {
        let (tx, rx) = oneshot::channel::<()>();
        let (ready, ready_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(4)
                .max_blocking_threads(256)
                .enable_all()
                .build()
                .unwrap()
                .block_on(async move {
                    let listener = Listener::tcp("127.0.0.1:0").await.unwrap();
                    ready.send(listener.local_addr().unwrap()).unwrap();
                    let config = NetConfig {
                        server_name: role.announcement(),
                        max_connections: 4096,
                        ..NetConfig::default()
                    };
                    serve(vec![listener], handler, config, Arc::new(AllowAll), async {
                        let _ = rx.await;
                    })
                    .await;
                });
        });
        Self {
            addr: ready_rx.recv().unwrap(),
            stop: Some(tx),
            thread: Some(thread),
        }
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn upstream(role: Role, addr: SocketAddr) -> Arc<ClientUpstream> {
    ClientUpstream::connect(UpstreamConfig {
        role,
        addr: ServerAddr::Tcp(addr.to_string()),
        ca_pem: None,
        token: None,
        max_connections: 16,
        retry: RetryPolicy::default(),
        timeout: Duration::from_secs(30),
    })
    .expect("the tier above is up")
}

pub type StoreServer = Server<FsBlobStore, SqliteStore>;
type CacheTier = ReadHandler<CachingReader<Arc<ClientUpstream>, MemoryStore>>;
type DaemonTier = ReadHandler<CachingReader<Arc<ClientUpstream>, DiskStore>>;

/// The whole fleet, on durable stores, in this process.
pub struct Fleet {
    pub server: SocketAddr,
    pub cache: SocketAddr,
    /// The first daemon, which single checkouts use.
    pub daemon: SocketAddr,
    /// Every daemon, one per simulated node.
    pub daemons: Vec<SocketAddr>,
    server_handle: Arc<StoreServer>,
    cache_tier: Arc<CacheTier>,
    daemon_tiers: Vec<Arc<DaemonTier>>,
    _nodes: Vec<Node>,
    dir: tempfile::TempDir,
}

impl Fleet {
    /// A fleet with one daemon.
    pub fn start() -> Self {
        Self::start_with(1)
    }

    /// A fleet with `daemons` daemons, as that many nodes would have, all
    /// behind the one cache.
    pub fn start_with(daemons: usize) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let server_handle: Arc<StoreServer> = Arc::new(
            Server::new(
                FsBlobStore::open(dir.path().join("blobs")).unwrap(),
                SqliteStore::open(dir.path().join("meta.db")).unwrap(),
            )
            .with_eager::<Skips>()
            .with_eager::<PathIndex>()
            .with_eager::<Blame>(),
        );
        let server = Node::start(Role::Server, Arc::clone(&server_handle));
        let cache_tier: Arc<CacheTier> = Arc::new(ReadHandler::new(CachingReader::new(
            upstream(Role::Cache, server.addr),
            MemoryStore::new(512 << 20, Duration::from_secs(60)),
        )));
        let cache = Node::start(Role::Cache, Arc::clone(&cache_tier));
        let mut nodes = vec![server, cache];
        let mut tiers = Vec::new();
        let mut addrs = Vec::new();
        for n in 0..daemons.max(1) {
            let tier: Arc<DaemonTier> = Arc::new(ReadHandler::new(CachingReader::new(
                upstream(Role::Daemon, nodes[1].addr),
                DiskStore::open(
                    dir.path().join(format!("daemon{n}")),
                    2 << 30,
                    8 << 20,
                    Duration::from_secs(60),
                )
                .unwrap(),
            )));
            let node = Node::start(Role::Daemon, Arc::clone(&tier));
            addrs.push(node.addr);
            tiers.push(tier);
            nodes.push(node);
        }
        Self {
            server: nodes[0].addr,
            cache: nodes[1].addr,
            daemon: addrs[0],
            daemons: addrs,
            server_handle,
            cache_tier,
            daemon_tiers: tiers,
            _nodes: nodes,
            dir,
        }
    }

    /// Put `files` files, about `file_bytes` each, in about `dirs` directories
    /// into `main`, and return the changeset.
    pub fn populate(&self, files: usize, dirs: usize, file_bytes: usize) -> ChangesetId {
        let mut changes = Vec::with_capacity(files);
        for i in 0..files {
            // Compressible, but different in every file.
            let mut content = format!("file {i} of the benchmark repository\n").into_bytes();
            while content.len() < file_bytes {
                let more = format!(
                    "line {} of file {i}: {}\n",
                    content.len(),
                    i * 31 + content.len()
                );
                content.extend_from_slice(more.as_bytes());
            }
            let blob = self.server_handle.upload_blob(&repo(), content).unwrap();
            changes.push(Change::Upsert {
                path: RepoPath::new(&format!("d{}/s{}/f{i}.txt", i % dirs.max(1), i % 7)).unwrap(),
                blob,
                mode: FileMode::Regular,
            });
        }
        let made = self
            .server_handle
            .create_changeset(
                &repo(),
                NewChangeset {
                    parents: vec![],
                    changes,
                    author: "bench".into(),
                    message: "the benchmark repository".into(),
                    timestamp_secs: 1_700_000_000,
                },
            )
            .unwrap();
        self.server_handle
            .land(&repo(), &made.id, &main_ref())
            .unwrap();
        made.id
    }

    /// Put these files into `main` and return the changeset.
    pub fn populate_files(&self, files: &[(String, Vec<u8>)]) -> ChangesetId {
        let mut changes = Vec::with_capacity(files.len());
        for (path, content) in files {
            let blob = self
                .server_handle
                .upload_blob(&repo(), content.clone())
                .unwrap();
            changes.push(Change::Upsert {
                path: RepoPath::new(path).unwrap(),
                blob,
                mode: FileMode::Regular,
            });
        }
        let made = self
            .server_handle
            .create_changeset(
                &repo(),
                NewChangeset {
                    parents: vec![],
                    changes,
                    author: "bench".into(),
                    message: "files".into(),
                    timestamp_secs: 1_700_000_000,
                },
            )
            .unwrap();
        self.server_handle
            .land(&repo(), &made.id, &main_ref())
            .unwrap();
        made.id
    }

    /// How many object requests each tier answered itself and had to ask above
    /// for, as `(answered_here, asked_above)`.
    fn counters(text: &str) -> (u64, u64) {
        let value = |name: &str| {
            text.lines()
                .find(|l| l.starts_with(&format!("graftwood_{name}{{")))
                .and_then(|l| l.rsplit(' ').next())
                .and_then(|v| v.parse().ok())
                .unwrap_or(0)
        };
        (
            value("requests_answered_here_total"),
            value("upstream_requests_total"),
        )
    }

    /// The daemons' counters, added together.
    pub fn daemon_counters(&self) -> (u64, u64) {
        self.daemon_tiers
            .iter()
            .map(|tier| {
                let mut out = Prom::new("daemon");
                tier.report(&mut out);
                Self::counters(&out.finish())
            })
            .fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1))
    }

    pub fn cache_counters(&self) -> (u64, u64) {
        let mut out = Prom::new("cache");
        self.cache_tier.report(&mut out);
        Self::counters(&out.finish())
    }

    pub fn scratch(&self) -> &std::path::Path {
        self.dir.path()
    }

    /// The server, for checks that go behind the wire.
    pub fn server_handle(&self) -> &Arc<StoreServer> {
        &self.server_handle
    }

    /// Where the database and blobs live, for backups.
    pub fn database_path(&self) -> std::path::PathBuf {
        self.dir.path().join("meta.db")
    }

    pub fn blobs_path(&self) -> std::path::PathBuf {
        self.dir.path().join("blobs")
    }
}

/// A sorted set of latencies.
#[derive(Clone, Debug, Default)]
pub struct Latencies(Vec<Duration>);

impl Latencies {
    pub fn push(&mut self, d: Duration) {
        self.0.push(d);
    }

    pub fn extend(&mut self, other: Latencies) {
        self.0.extend(other.0);
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// The `p`th percentile (0 to 100), in milliseconds.
    pub fn percentile_ms(&self, p: f64) -> f64 {
        if self.0.is_empty() {
            return 0.0;
        }
        let mut sorted = self.0.clone();
        sorted.sort();
        let rank = ((p / 100.0) * (sorted.len() - 1) as f64).round() as usize;
        sorted[rank].as_secs_f64() * 1000.0
    }

    fn summary(&self) -> Value {
        json!({
            "count": self.len(),
            "p50_ms": self.percentile_ms(50.0),
            "p95_ms": self.percentile_ms(95.0),
            "p99_ms": self.percentile_ms(99.0),
            "max_ms": self.percentile_ms(100.0),
        })
    }
}

// ---------------------------------------------------------------------------
// Merge rate

/// The outcome of the merge-rate run.
#[derive(Clone, Debug)]
pub struct MergeReport {
    pub writers: usize,
    pub seconds: f64,
    pub landed: u64,
    pub rebased: u64,
    pub retried: u64,
    pub failed: u64,
    /// What the first failed landing was, so a failure in a test says why.
    pub first_failure: Option<String>,
    pub latency: Latencies,
}

impl MergeReport {
    pub fn per_second(&self) -> f64 {
        self.landed as f64 / self.seconds.max(f64::EPSILON)
    }

    pub fn json(&self) -> Value {
        json!({
            "writers": self.writers,
            "seconds": self.seconds,
            "landed": self.landed,
            "per_second": self.per_second(),
            "per_day_at_this_rate": self.per_second() * targets::SECONDS_PER_DAY,
            "target_per_second": targets::merges_per_second(),
            "headroom": self.per_second() / targets::merges_per_second(),
            "rebased": self.rebased,
            "retried": self.retried,
            "failed": self.failed,
            "latency": self.latency.summary(),
            "meets_target": self.per_second() >= targets::merges_per_second() && self.failed == 0,
        })
    }
}

/// `writers` threads each upload a file, create a changeset on the current
/// tip of `main` and land it, for `duration`. They write different paths, as
/// independent agents do, so what is measured is the landing, not conflicts.
pub fn merge_rate(fleet: &Fleet, writers: usize, duration: Duration) -> MergeReport {
    let deadline = Instant::now() + duration;
    let started = Instant::now();
    let (landed, rebased, retried, failed) = (
        Arc::new(AtomicU64::new(0)),
        Arc::new(AtomicU64::new(0)),
        Arc::new(AtomicU64::new(0)),
        Arc::new(AtomicU64::new(0)),
    );
    let first_failure = Arc::new(std::sync::Mutex::new(None::<String>));
    let mut handles = Vec::new();
    for writer in 0..writers {
        let addr = fleet.server;
        let first_failure = Arc::clone(&first_failure);
        let (landed, rebased, retried, failed) = (
            Arc::clone(&landed),
            Arc::clone(&rebased),
            Arc::clone(&retried),
            Arc::clone(&failed),
        );
        handles.push(std::thread::spawn(move || {
            let mut latency = Latencies::default();
            let mut client = Client::connect_tcp(addr, &Options::default()).unwrap();
            let mut n = 0u64;
            while Instant::now() < deadline {
                n += 1;
                let t = Instant::now();
                let result = (|| -> Result<LandOutcome, graftwood_client::ClientError> {
                    let blob = client
                        .upload_blob(&repo(), format!("writer {writer} change {n}\n").as_bytes())?;
                    let tip = client.get_ref(&repo(), &main_ref())?;
                    let created = client.create_changeset(
                        &repo(),
                        NewChangeset {
                            parents: tip.into_iter().collect(),
                            changes: vec![Change::Upsert {
                                path: RepoPath::new(&format!("w{writer}/c{n}.txt")).unwrap(),
                                blob,
                                mode: FileMode::Regular,
                            }],
                            author: format!("writer-{writer}"),
                            message: format!("change {n}"),
                            timestamp_secs: 1_700_000_000 + n as i64,
                        },
                    )?;
                    client.land(&repo(), &created.id, &main_ref())
                })();
                match result {
                    Ok(LandOutcome::Landed {
                        rebased: r,
                        attempts,
                        ..
                    }) => {
                        latency.push(t.elapsed());
                        landed.fetch_add(1, Ordering::Relaxed);
                        rebased.fetch_add(u64::from(r > 0), Ordering::Relaxed);
                        retried.fetch_add(u64::from(attempts.saturating_sub(1)), Ordering::Relaxed);
                    }
                    Ok(LandOutcome::AlreadyLanded { .. }) => {
                        latency.push(t.elapsed());
                        landed.fetch_add(1, Ordering::Relaxed);
                    }
                    other => {
                        first_failure
                            .lock()
                            .unwrap()
                            .get_or_insert_with(|| format!("{other:?}"));
                        failed.fetch_add(1, Ordering::Relaxed);
                    }
                }
            }
            latency
        }));
    }
    let mut latency = Latencies::default();
    for h in handles {
        latency.extend(h.join().unwrap());
    }
    MergeReport {
        writers,
        seconds: started.elapsed().as_secs_f64(),
        landed: landed.load(Ordering::Relaxed),
        rebased: rebased.load(Ordering::Relaxed),
        retried: retried.load(Ordering::Relaxed),
        failed: failed.load(Ordering::Relaxed),
        first_failure: first_failure.lock().unwrap().take(),
        latency,
    }
}

// ---------------------------------------------------------------------------
// Checkout

/// One complete checkout of `rev` through the daemon into a fresh directory,
/// the way a CI job does it: a new client cache each time, so what is fast is
/// the daemon and not the client's own disk. Returns how many files it wrote.
pub fn one_checkout(daemon: SocketAddr, rev: &ChangesetId, work: &std::path::Path) -> usize {
    one_checkout_sparse(daemon, rev, work, &[])
}

/// The same, limited to the directories in `sparse` (all files if empty).
pub fn one_checkout_sparse(
    daemon: SocketAddr,
    rev: &ChangesetId,
    work: &std::path::Path,
    sparse: &[String],
) -> usize {
    let sparse = graftwood_client::workcopy::normalize_sparse(sparse).expect("valid directories");
    std::fs::create_dir_all(work).unwrap();
    let cache = Arc::new(DiskCache::open(work.join("cache"), 4 << 30).unwrap());
    let fetcher = SharedFetcher::new(
        move || Client::connect_tcp(daemon, &Options::default()),
        Arc::clone(&cache),
        repo(),
        FETCH_THREADS,
        RetryPolicy::default(),
    );
    let selector = SparseSelector::new(sparse.clone());
    let t_fetch = Instant::now();
    let files = fetcher
        .fetch_changeset(rev, &selector, FETCH_THREADS)
        .expect("the fetch works");
    let fetch_took = t_fetch.elapsed();
    let t_write = Instant::now();
    let mut reader = Client::connect_tcp(daemon, &Options::default()).unwrap();
    let mut remote = Remote::new(&mut reader, &cache, repo());
    materialize(&work.join("tree"), &repo(), None, &mut remote, rev, &sparse)
        .expect("the checkout works");
    if std::env::var("GW_BENCH_PHASES").is_ok() {
        eprintln!(
            "phases: fetch {:?}, write {:?}",
            fetch_took,
            t_write.elapsed()
        );
    }
    files.len()
}

#[derive(Clone, Debug)]
pub struct CheckoutReport {
    pub files: usize,
    pub cold: Duration,
    pub warm: Latencies,
    pub jobs: usize,
    pub seconds: f64,
    pub completed: u64,
    pub concurrent: Latencies,
}

impl CheckoutReport {
    pub fn per_second(&self) -> f64 {
        self.completed as f64 / self.seconds.max(f64::EPSILON)
    }

    pub fn json(&self) -> Value {
        let target = targets::checkouts_per_second();
        json!({
            "files": self.files,
            "cold_ms": self.cold.as_secs_f64() * 1000.0,
            "warm": self.warm.summary(),
            "concurrent_jobs": self.jobs,
            "seconds": self.seconds,
            "per_second": self.per_second(),
            "per_day_at_this_rate": self.per_second() * targets::SECONDS_PER_DAY,
            "target_per_second": target,
            "daemons_needed_for_target": (target / self.per_second().max(f64::EPSILON)).ceil(),
            "concurrent": self.concurrent.summary(),
        })
    }
}

/// Latency of one checkout cold (an empty daemon) and warm, then throughput of
/// `jobs` checkouts running at once for `duration`.
pub fn checkout(
    fleet: &Fleet,
    rev: &ChangesetId,
    warm_runs: usize,
    jobs: usize,
    duration: Duration,
) -> CheckoutReport {
    let scratch = fleet.scratch().join("checkouts");
    let started = Instant::now();
    let files = one_checkout(fleet.daemon, rev, &scratch.join("cold"));
    let cold = started.elapsed();
    let _ = std::fs::remove_dir_all(scratch.join("cold"));

    let mut warm = Latencies::default();
    for i in 0..warm_runs {
        let dir = scratch.join(format!("warm{i}"));
        let t = Instant::now();
        one_checkout(fleet.daemon, rev, &dir);
        warm.push(t.elapsed());
        let _ = std::fs::remove_dir_all(&dir);
    }

    let deadline = Instant::now() + duration;
    let t0 = Instant::now();
    let completed = Arc::new(AtomicU64::new(0));
    let mut handles = Vec::new();
    for job in 0..jobs {
        let completed = Arc::clone(&completed);
        let dir = scratch.join(format!("job{job}"));
        let (daemon, rev) = (fleet.daemon, *rev);
        handles.push(std::thread::spawn(move || {
            let mut latency = Latencies::default();
            let mut n = 0;
            while Instant::now() < deadline {
                n += 1;
                let work = dir.join(n.to_string());
                let t = Instant::now();
                one_checkout(daemon, &rev, &work);
                latency.push(t.elapsed());
                completed.fetch_add(1, Ordering::Relaxed);
                let _ = std::fs::remove_dir_all(&work);
            }
            latency
        }));
    }
    let mut concurrent = Latencies::default();
    for h in handles {
        concurrent.extend(h.join().unwrap());
    }
    CheckoutReport {
        files,
        cold,
        warm,
        jobs,
        seconds: t0.elapsed().as_secs_f64(),
        completed: completed.load(Ordering::Relaxed),
        concurrent,
    }
}

// ---------------------------------------------------------------------------
// Hit rate

#[derive(Clone, Debug)]
pub struct HitRateReport {
    pub checkouts: usize,
    /// Daemons (nodes) behind the cache.
    pub nodes: usize,
    /// `(answered here, asked above)` per tier.
    pub daemon: (u64, u64),
    pub cache: (u64, u64),
}

fn rate((here, above): (u64, u64)) -> f64 {
    if here + above == 0 {
        1.0
    } else {
        here as f64 / (here + above) as f64
    }
}

impl HitRateReport {
    pub fn daemon_rate(&self) -> f64 {
        rate(self.daemon)
    }

    pub fn cache_rate(&self) -> f64 {
        rate(self.cache)
    }

    /// The best the cache can do for an object nobody has asked for yet:
    /// the first node to want it misses, and the other nodes hit. It reaches
    /// the target only with 100 nodes or more, which is the point of a fleet.
    pub fn cache_ceiling(&self) -> f64 {
        (self.nodes.max(1) - 1) as f64 / self.nodes.max(1) as f64
    }

    pub fn json(&self) -> Value {
        json!({
            "checkouts": self.checkouts,
            "nodes": self.nodes,
            "daemon": { "answered_here": self.daemon.0, "asked_above": self.daemon.1, "hit_rate": self.daemon_rate() },
            "cache": {
                "answered_here": self.cache.0,
                "asked_above": self.cache.1,
                "hit_rate": self.cache_rate(),
                "ceiling_with_these_nodes": self.cache_ceiling(),
                "nodes_for_target": (1.0 / (1.0 - targets::HIT_RATE)).ceil(),
            },
            "target": targets::HIT_RATE,
            // The daemon, once warm. The cache's rate depends on how many
            // nodes share it, so it is reported against its ceiling instead.
            "meets_target": self.daemon_rate() >= targets::HIT_RATE,
        })
    }
}

/// A CI-like run: `checkouts` jobs, spread over the nodes, check out the tip,
/// with a new revision landing now and then, as a day on a busy repository
/// goes. Every node first checks out once (a fleet's hit rate is a steady
/// state, not the cold start), and the counters are read for the run alone.
pub fn hit_rate(fleet: &Fleet, checkouts: usize, new_revision_every: usize) -> HitRateReport {
    let mut client = Client::connect_tcp(fleet.server, &Options::default()).unwrap();
    let scratch = fleet.scratch().join("hits");
    let tip = client.get_ref(&repo(), &main_ref()).unwrap().unwrap();
    for (n, daemon) in fleet.daemons.iter().enumerate() {
        let dir = scratch.join(format!("warm-up-{n}"));
        one_checkout(*daemon, &tip, &dir);
        let _ = std::fs::remove_dir_all(&dir);
    }
    let (daemon_before, cache_before) = (fleet.daemon_counters(), fleet.cache_counters());
    for i in 0..checkouts {
        if new_revision_every > 0 && i > 0 && i % new_revision_every == 0 {
            // Someone lands a small change, so the next checkouts want a
            // revision the tiers have not seen (most of its files are old).
            let tip = client.get_ref(&repo(), &main_ref()).unwrap();
            let blob = client
                .upload_blob(&repo(), format!("churn {i}\n").as_bytes())
                .unwrap();
            let made = client
                .create_changeset(
                    &repo(),
                    NewChangeset {
                        parents: tip.into_iter().collect(),
                        changes: vec![Change::Upsert {
                            path: RepoPath::new(&format!("churn/c{i}.txt")).unwrap(),
                            blob,
                            mode: FileMode::Regular,
                        }],
                        author: "churn".into(),
                        message: format!("churn {i}"),
                        timestamp_secs: 1_700_100_000 + i as i64,
                    },
                )
                .unwrap();
            client.land(&repo(), &made.id, &main_ref()).unwrap();
        }
        let tip = client.get_ref(&repo(), &main_ref()).unwrap().unwrap();
        let dir = scratch.join(i.to_string());
        one_checkout(fleet.daemons[i % fleet.daemons.len()], &tip, &dir);
        let _ = std::fs::remove_dir_all(&dir);
    }
    let sub = |after: (u64, u64), before: (u64, u64)| (after.0 - before.0, after.1 - before.1);
    HitRateReport {
        checkouts,
        nodes: fleet.daemons.len(),
        daemon: sub(fleet.daemon_counters(), daemon_before),
        cache: sub(fleet.cache_counters(), cache_before),
    }
}

// ---------------------------------------------------------------------------
// Soak

/// Memory the process holds, in kilobytes (resident set size), or 0.
pub fn rss_kb() -> u64 {
    std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()
        .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse().ok())
        .unwrap_or(0)
}

/// Open file descriptors in this process, or 0.
pub fn open_fds() -> u64 {
    ["/dev/fd", "/proc/self/fd"]
        .iter()
        .find_map(|dir| std::fs::read_dir(dir).ok())
        .map_or(0, |d| d.count() as u64)
}

#[derive(Clone, Debug)]
pub struct SoakReport {
    pub seconds: f64,
    pub landed: u64,
    pub checkouts: u64,
    pub errors: u64,
    /// p95 landing latency over the first and the last quarter of the run, in
    /// milliseconds: if it climbs, something is degrading with time.
    pub landing_p95_first_quarter_ms: f64,
    pub landing_p95_last_quarter_ms: f64,
    /// The same for the median. A quarter of a short run holds a few dozen
    /// landings, so one stalled disk flush decides its p95; the median says
    /// whether landing got slower, and is what `problems` judges.
    pub landing_p50_first_quarter_ms: f64,
    pub landing_p50_last_quarter_ms: f64,
    /// Resident memory and open descriptors when the run was half over and
    /// when it ended. Growth in the second half is what a leak looks like.
    pub rss_mid_kb: u64,
    pub rss_end_kb: u64,
    pub fds_mid: u64,
    pub fds_end: u64,
}

impl SoakReport {
    pub fn json(&self) -> Value {
        json!({
            "seconds": self.seconds,
            "landed": self.landed,
            "checkouts": self.checkouts,
            "errors": self.errors,
            "landing_p95_first_quarter_ms": self.landing_p95_first_quarter_ms,
            "landing_p95_last_quarter_ms": self.landing_p95_last_quarter_ms,
            "landing_p50_first_quarter_ms": self.landing_p50_first_quarter_ms,
            "landing_p50_last_quarter_ms": self.landing_p50_last_quarter_ms,
            "rss_mid_kb": self.rss_mid_kb,
            "rss_end_kb": self.rss_end_kb,
            "fds_mid": self.fds_mid,
            "fds_end": self.fds_end,
        })
    }

    /// What a healthy soak looks like: no errors, landing latency not
    /// climbing, memory and descriptors not growing through the second half.
    /// The bounds are loose on purpose: they catch a leak or a slowdown with
    /// time, not a slow machine.
    pub fn problems(&self) -> Vec<String> {
        let mut out = Vec::new();
        if self.errors > 0 {
            out.push(format!("{} operations failed", self.errors));
        }
        if self.landed == 0 || self.checkouts == 0 {
            out.push("the load did not run".into());
        }
        // Landing includes retries, and the backup is taken under load; on a
        // shared CI disk one flush can stall a handful of landings for seconds.
        // The median ignores that, and still moves if landing slows with time.
        if self.landing_p50_last_quarter_ms > 8.0 * self.landing_p50_first_quarter_ms.max(50.0) {
            out.push(format!(
                "median landing went from {:.0} ms to {:.0} ms",
                self.landing_p50_first_quarter_ms, self.landing_p50_last_quarter_ms
            ));
        }
        if self.rss_mid_kb > 0
            && self.rss_end_kb > self.rss_mid_kb + self.rss_mid_kb / 3 + 64 * 1024
        {
            out.push(format!(
                "memory grew from {} MB to {} MB in the second half",
                self.rss_mid_kb / 1024,
                self.rss_end_kb / 1024
            ));
        }
        if self.fds_end > self.fds_mid + 64 {
            out.push(format!(
                "open descriptors grew from {} to {} in the second half",
                self.fds_mid, self.fds_end
            ));
        }
        out
    }
}

/// Steady mixed load for `duration`: `writers` landing changes, with a short
/// pause between, and `readers` checking out the tip through the daemons,
/// as a busy repository does all day. `during` runs once, on its own thread,
/// halfway through, for things that should happen under load (a backup).
pub fn soak(
    fleet: &Fleet,
    duration: Duration,
    writers: usize,
    readers: usize,
    during: impl FnOnce() + Send,
) -> SoakReport {
    let started = Instant::now();
    let deadline = started + duration;
    let errors = Arc::new(AtomicU64::new(0));
    let checkouts = Arc::new(AtomicU64::new(0));
    let (rss_mid, fds_mid) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    let mut report = SoakReport {
        seconds: 0.0,
        landed: 0,
        checkouts: 0,
        errors: 0,
        landing_p95_first_quarter_ms: 0.0,
        landing_p95_last_quarter_ms: 0.0,
        landing_p50_first_quarter_ms: 0.0,
        landing_p50_last_quarter_ms: 0.0,
        rss_mid_kb: 0,
        rss_end_kb: 0,
        fds_mid: 0,
        fds_end: 0,
    };
    std::thread::scope(|scope| {
        let mut landing = Vec::new();
        for writer in 0..writers {
            let (server, errors) = (fleet.server, Arc::clone(&errors));
            landing.push(scope.spawn(move || {
                let mut samples: Vec<(Duration, Duration)> = Vec::new(); // (since start, latency)
                let mut client = Client::connect_tcp(server, &Options::default()).unwrap();
                let mut n = 0u64;
                while Instant::now() < deadline {
                    n += 1;
                    let t = Instant::now();
                    let ok = (|| -> Result<(), graftwood_client::ClientError> {
                        let blob = client.upload_blob(
                            &repo(),
                            format!("soak writer {writer} change {n}\n").as_bytes(),
                        )?;
                        let tip = client.get_ref(&repo(), &main_ref())?;
                        let made = client.create_changeset(
                            &repo(),
                            NewChangeset {
                                parents: tip.into_iter().collect(),
                                changes: vec![Change::Upsert {
                                    path: RepoPath::new(&format!("soak/w{writer}/c{n}.txt"))
                                        .unwrap(),
                                    blob,
                                    mode: FileMode::Regular,
                                }],
                                author: format!("soak-{writer}"),
                                message: format!("soak {n}"),
                                timestamp_secs: 1_700_200_000 + n as i64,
                            },
                        )?;
                        match client.land(&repo(), &made.id, &main_ref())? {
                            LandOutcome::Landed { .. } | LandOutcome::AlreadyLanded { .. } => {
                                Ok(())
                            }
                            other => Err(graftwood_client::ClientError::Protocol(format!(
                                "{other:?}"
                            ))),
                        }
                    })();
                    match ok {
                        Ok(()) => samples.push((started.elapsed(), t.elapsed())),
                        Err(_) => {
                            errors.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                    std::thread::sleep(Duration::from_millis(40));
                }
                samples
            }));
        }
        let mut reading = Vec::new();
        for reader in 0..readers {
            let (daemon, server, errors, checkouts) = (
                fleet.daemons[reader % fleet.daemons.len()],
                fleet.server,
                Arc::clone(&errors),
                Arc::clone(&checkouts),
            );
            let scratch = fleet.scratch().join(format!("soak-reader-{reader}"));
            reading.push(scope.spawn(move || {
                let mut client = Client::connect_tcp(server, &Options::default()).unwrap();
                let mut n = 0u64;
                while Instant::now() < deadline {
                    n += 1;
                    let tip = match client.get_ref(&repo(), &main_ref()) {
                        Ok(Some(tip)) => tip,
                        _ => {
                            errors.fetch_add(1, Ordering::Relaxed);
                            continue;
                        }
                    };
                    let dir = scratch.join(n.to_string());
                    let result = std::panic::catch_unwind(|| one_checkout(daemon, &tip, &dir));
                    let _ = std::fs::remove_dir_all(&dir);
                    match result {
                        Ok(_) => {
                            checkouts.fetch_add(1, Ordering::Relaxed);
                        }
                        Err(_) => {
                            errors.fetch_add(1, Ordering::Relaxed);
                        }
                    }
                }
            }));
        }
        let during_thread = scope.spawn(move || {
            std::thread::sleep(duration / 2);
            during();
        });
        // Sample memory and descriptors at the half-way mark.
        let (rss_mid, fds_mid) = (Arc::clone(&rss_mid), Arc::clone(&fds_mid));
        let sampler = scope.spawn(move || {
            std::thread::sleep(duration / 2);
            rss_mid.store(rss_kb(), Ordering::Relaxed);
            fds_mid.store(open_fds(), Ordering::Relaxed);
        });
        let mut all: Vec<(Duration, Duration)> = Vec::new();
        for h in landing {
            all.extend(h.join().unwrap());
        }
        for h in reading {
            h.join().unwrap();
        }
        during_thread.join().unwrap();
        sampler.join().unwrap();
        let quarter = |from: f64, to: f64, p: f64| {
            let mut l = Latencies::default();
            for (at, took) in &all {
                let f = at.as_secs_f64() / duration.as_secs_f64();
                if f >= from && f < to {
                    l.push(*took);
                }
            }
            l.percentile_ms(p)
        };
        report.landed = all.len() as u64;
        report.landing_p95_first_quarter_ms = quarter(0.0, 0.25, 95.0);
        report.landing_p95_last_quarter_ms = quarter(0.75, 1.01, 95.0);
        report.landing_p50_first_quarter_ms = quarter(0.0, 0.25, 50.0);
        report.landing_p50_last_quarter_ms = quarter(0.75, 1.01, 50.0);
    });
    report.seconds = started.elapsed().as_secs_f64();
    report.checkouts = checkouts.load(Ordering::Relaxed);
    report.errors = errors.load(Ordering::Relaxed);
    report.rss_mid_kb = rss_mid.load(Ordering::Relaxed);
    report.rss_end_kb = rss_kb();
    report.fds_mid = fds_mid.load(Ordering::Relaxed);
    report.fds_end = open_fds();
    report
}
