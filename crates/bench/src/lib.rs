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
use graftwood_client::parallel::{RetryPolicy, SharedFetcher};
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

pub fn repo() -> RepoId {
    RepoId::new("bench").unwrap()
}

fn main_ref() -> RefName {
    RefName::new("main").unwrap()
}

/// A tier on its own thread, stopped when dropped.
struct Node {
    addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Node {
    fn start<H: Handler>(role: Role, handler: Arc<H>) -> Self {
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

type StoreServer = Server<FsBlobStore, SqliteStore>;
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
    let mut handles = Vec::new();
    for writer in 0..writers {
        let addr = fleet.server;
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
                    Ok(_) | Err(_) => {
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
        latency,
    }
}

// ---------------------------------------------------------------------------
// Checkout

/// One complete checkout of `rev` through the daemon into a fresh directory,
/// the way a CI job does it: a new client cache each time, so what is fast is
/// the daemon and not the client's own disk. Returns how many files it wrote.
pub fn one_checkout(daemon: SocketAddr, rev: &ChangesetId, work: &std::path::Path) -> usize {
    std::fs::create_dir_all(work).unwrap();
    let cache = Arc::new(DiskCache::open(work.join("cache"), 4 << 30).unwrap());
    let fetcher = SharedFetcher::new(
        move || Client::connect_tcp(daemon, &Options::default()),
        Arc::clone(&cache),
        repo(),
        4,
        RetryPolicy::default(),
    );
    let selector = SparseSelector::new(vec![]);
    let t_fetch = Instant::now();
    let files = fetcher
        .fetch_changeset(rev, &selector, 4)
        .expect("the fetch works");
    let fetch_took = t_fetch.elapsed();
    let t_write = Instant::now();
    let mut reader = Client::connect_tcp(daemon, &Options::default()).unwrap();
    let mut remote = Remote::new(&mut reader, &cache, repo());
    materialize(&work.join("tree"), &repo(), None, &mut remote, rev, &[])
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
