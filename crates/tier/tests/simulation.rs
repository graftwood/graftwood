//! Hermetic simulation of a whole fleet (task 8.7, ADR 0058).
//!
//! A seeded random generator drives a server, a cache and a daemon, all in
//! this process on loopback, through a long run of writes, reads from every
//! tier, and failures: the server stopping and coming back, the cache and
//! daemon restarting empty, requests refused at random. A model of the
//! repository, kept by the test from what it asked for and never from what
//! the system answered, is checked against everything the system says.
//!
//! The properties it holds the system to:
//! - a read through any tier returns exactly the model's bytes, or an error,
//!   but never different bytes, whatever is down or restarting;
//! - when everything is up, every read succeeds;
//! - a write either lands, with exactly the model's files, or errors and
//!   leaves `main` unmoved;
//! - `main` only moves forward, and every earlier tip stays an ancestor;
//! - the ref update log records exactly the tips that landed, in order.
//!
//! A failure prints its seed. `GW_SIM_SEED=n` runs only that seed, and
//! `GW_SIM_SEEDS=n` runs n seeds (default 12). The same seed makes the same
//! choices, so a failure can be replayed.

mod common;

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::Duration;

use common::*;
use graftwood_client::Client;
use graftwood_core::{Change, ChangesetId, FileMode, RefName, RepoId, RepoPath, TreeEntry, TreeId};
use graftwood_net::{Handler, Identity};
use graftwood_proto::wire::{ErrorCode, Reply, Request, WireError};
use graftwood_proto::{LandOutcome, NewChangeset};
use graftwood_server::InMemoryServer;
use graftwood_tier::disk::DiskStore;
use graftwood_tier::store::MemoryStore;
use graftwood_tier::{CachingReader, ClientUpstream, ReadHandler, Role};

fn repo() -> RepoId {
    RepoId::new("sim").unwrap()
}

fn main_ref() -> RefName {
    RefName::new("main").unwrap()
}

/// A small, fast, seedable generator, so a seed replays exactly.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }

    fn percent(&mut self, p: u64) -> bool {
        self.next() % 100 < p
    }
}

/// The server's handler, made able to refuse requests as an overloaded or
/// failing server would. It refuses before doing anything, so a refused
/// request has no effect.
struct Faulty {
    inner: InMemoryServer,
    refuse: AtomicU32,
}

impl Handler for Faulty {
    fn handle(&self, request: Request) -> Reply {
        self.handle_as(&Identity::anonymous(), request)
    }

    fn handle_as(&self, who: &Identity, request: Request) -> Reply {
        if self
            .refuse
            .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
            .is_ok()
        {
            return Err(WireError::new(ErrorCode::Unavailable, "simulated failure"));
        }
        self.inner.handle_as(who, request)
    }
}

type Files = BTreeMap<String, Vec<u8>>;

struct Snapshot {
    id: ChangesetId,
    files: Files,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tier {
    Server,
    Cache,
    Daemon,
}

struct World {
    rng: Rng,
    faulty: Arc<Faulty>,
    server: Option<Node>,
    server_addr: SocketAddr,
    cache: Node,
    cache_addr: SocketAddr,
    daemon: Node,
    daemon_addr: SocketAddr,
    daemon_dir: tempfile::TempDir,
    /// Every landed tip, oldest first, with the files it holds.
    tips: Vec<Snapshot>,
    /// Steps until a stopped server is started again.
    down_for: u32,
    counter: u64,
    trace: Vec<String>,
    /// One open connection per tier, reused until something restarts, so the
    /// run does not use up the machine's ports.
    conns: [Option<Client>; 3],
    /// Requests are being refused during this step (they are cleared at its
    /// end), so an error is expected.
    armed: bool,
}

const POOL: [&str; 9] = [
    "a.txt",
    "b.txt",
    "src/x.rs",
    "src/y.rs",
    "src/deep/z.rs",
    "docs/readme.md",
    "docs/guide/h.md",
    "bin/run",
    "c/d/e/f.txt",
];

fn cache_handler(server: SocketAddr) -> Arc<impl Handler> {
    Arc::new(ReadHandler::new(CachingReader::new(
        upstream(Role::Cache, server).unwrap(),
        MemoryStore::new(8 << 20, Duration::from_secs(60)),
    )))
}

fn daemon_handler(cache: SocketAddr, dir: &std::path::Path) -> Arc<impl Handler> {
    let handler: Arc<ReadHandler<CachingReader<Arc<ClientUpstream>, DiskStore>>> =
        Arc::new(ReadHandler::new(CachingReader::new(
            upstream(Role::Daemon, cache).unwrap(),
            DiskStore::open(dir, 16 << 20, 1 << 20, Duration::from_secs(60)).unwrap(),
        )));
    handler
}

impl World {
    fn new(seed: u64) -> Self {
        let faulty = Arc::new(Faulty {
            inner: InMemoryServer::in_memory(),
            refuse: AtomicU32::new(0),
        });
        let server = Node::start(Role::Server, Arc::clone(&faulty));
        let server_addr = server.addr;
        let cache = Node::start(Role::Cache, cache_handler(server_addr));
        let cache_addr = cache.addr;
        let daemon_dir = tempfile::tempdir().unwrap();
        let daemon = Node::start(Role::Daemon, daemon_handler(cache_addr, daemon_dir.path()));
        let daemon_addr = daemon.addr;
        Self {
            rng: Rng::new(seed),
            faulty,
            server: Some(server),
            server_addr,
            cache,
            cache_addr,
            daemon,
            daemon_addr,
            daemon_dir,
            tips: Vec::new(),
            down_for: 0,
            counter: 0,
            trace: Vec::new(),
            conns: [None, None, None],
            armed: false,
        }
    }

    fn addr(&self, tier: Tier) -> SocketAddr {
        match tier {
            Tier::Server => self.server_addr,
            Tier::Cache => self.cache_addr,
            Tier::Daemon => self.daemon_addr,
        }
    }

    fn slot(tier: Tier) -> usize {
        match tier {
            Tier::Server => 0,
            Tier::Cache => 1,
            Tier::Daemon => 2,
        }
    }

    /// The connection to a tier, opened if there is none. Hand it back with
    /// `give` if it is still good.
    fn take(&mut self, tier: Tier) -> Result<Client, String> {
        match self.conns[Self::slot(tier)].take() {
            Some(c) => Ok(c),
            None => Client::connect_tcp(self.addr(tier), &graftwood_client::Options::default())
                .map_err(|e| e.to_string()),
        }
    }

    fn give(&mut self, tier: Tier, client: Client) {
        self.conns[Self::slot(tier)] = Some(client);
    }

    /// A restart closes connections to the thing restarted, and a stopped
    /// server takes the tiers' upstream connections with it.
    fn forget_connections(&mut self) {
        self.conns = [None, None, None];
    }

    fn everything_up(&self) -> bool {
        self.server.is_some()
    }

    fn note(&mut self, line: impl Into<String>) {
        self.trace.push(line.into());
    }

    // -- model ---------------------------------------------------------

    fn tip(&self) -> Option<&Snapshot> {
        self.tips.last()
    }

    fn fresh_content(&mut self) -> Vec<u8> {
        self.counter += 1;
        format!("content {} of {}\n", self.counter, self.rng.next() % 1000).into_bytes()
    }

    /// Edits to the files in `base`, touching only paths in `allowed`.
    fn edits(&mut self, base: &Files, allowed: &[&'static str]) -> Vec<(String, Option<Vec<u8>>)> {
        let count = 1 + self.rng.below(3);
        let mut chosen: Vec<&'static str> = Vec::new();
        for _ in 0..count {
            let path = allowed[self.rng.below(allowed.len())];
            if !chosen.contains(&path) {
                chosen.push(path);
            }
        }
        chosen
            .into_iter()
            .map(|path| {
                if base.contains_key(path) && self.rng.percent(25) {
                    (path.to_owned(), None)
                } else {
                    (path.to_owned(), Some(self.fresh_content()))
                }
            })
            .collect()
    }

    // -- steps ---------------------------------------------------------

    fn write(&mut self, stale: bool) -> Result<(), String> {
        let (base_idx, allowed): (Option<usize>, Vec<&'static str>) = if self.tips.is_empty() {
            (None, POOL.to_vec())
        } else if stale && self.tips.len() > 2 {
            // Build on an old tip, using only paths nothing has changed
            // since, so the landing rebases without a conflict.
            let idx = self.rng.below(self.tips.len() - 1);
            let allowed: Vec<&'static str> = POOL
                .iter()
                .copied()
                .filter(|p| {
                    self.tips[idx..]
                        .windows(2)
                        .all(|w| w[0].files.get(*p) == w[1].files.get(*p))
                })
                .collect();
            if allowed.is_empty() {
                self.note("write skipped: nothing is safe to change on that base");
                return Ok(());
            }
            (Some(idx), allowed)
        } else {
            (Some(self.tips.len() - 1), POOL.to_vec())
        };
        let base_files = base_idx
            .map(|i| self.tips[i].files.clone())
            .unwrap_or_default();
        let edits = self.edits(&base_files, &allowed);

        // Ask the system. Every call may fail if it is down or refusing.
        let mut c = self.take(Tier::Server)?;
        let mut changes = Vec::new();
        for (path, content) in &edits {
            changes.push(match content {
                Some(bytes) => Change::Upsert {
                    path: RepoPath::new(path).unwrap(),
                    blob: c.upload_blob(&repo(), bytes).map_err(|e| e.to_string())?,
                    mode: FileMode::Regular,
                },
                None => Change::Delete {
                    path: RepoPath::new(path).unwrap(),
                },
            });
        }
        let created = c
            .create_changeset(
                &repo(),
                NewChangeset {
                    parents: base_idx.map(|i| vec![self.tips[i].id]).unwrap_or_default(),
                    changes,
                    author: "sim".into(),
                    message: format!("step {}", self.trace.len()),
                    timestamp_secs: 1_700_000_000 + self.trace.len() as i64,
                },
            )
            .map_err(|e| e.to_string())?;
        let outcome = c
            .land(&repo(), &created.id, &main_ref())
            .map_err(|e| e.to_string())?;
        self.give(Tier::Server, c);

        // The files the model says main now has: the current tip's plus the
        // edits (they touch nothing that changed since their base).
        let mut expected = self.tip().map(|t| t.files.clone()).unwrap_or_default();
        for (path, content) in &edits {
            match content {
                Some(bytes) => expected.insert(path.clone(), bytes.clone()),
                None => expected.remove(path),
            };
        }
        match outcome {
            LandOutcome::Landed { tip, .. } => {
                self.tips.push(Snapshot {
                    id: tip,
                    files: expected,
                });
                Ok(())
            }
            other => Err(format!(
                "landing disjoint work should land, but got {other:?}"
            )),
        }
    }

    /// Read a file through a tier, by the protocol, exactly as a client does.
    fn read(
        &mut self,
        tier: Tier,
        at: &ChangesetId,
        path: &str,
    ) -> Result<Option<Vec<u8>>, String> {
        let mut c = self.take(tier)?;
        let answer = Self::read_with(&mut c, tier, at, path);
        if answer.is_ok() {
            self.give(tier, c);
        }
        answer
    }

    fn read_with(
        c: &mut Client,
        tier: Tier,
        at: &ChangesetId,
        path: &str,
    ) -> Result<Option<Vec<u8>>, String> {
        let root = c
            .get_root_tree(&repo(), at)
            .map_err(|e| e.to_string())?
            .ok_or_else(|| format!("{tier:?} has no root tree for {at}"))?;
        let mut tree_id: TreeId = root;
        let components: Vec<&str> = path.split('/').collect();
        for (i, name) in components.iter().enumerate() {
            let tree = c
                .get_tree(&repo(), &tree_id)
                .map_err(|e| e.to_string())?
                .ok_or_else(|| format!("{tier:?} is missing tree {tree_id}"))?;
            let Some((_, entry)) = tree.iter().find(|(n, _)| n.as_str() == *name) else {
                return Ok(None);
            };
            match (entry, i + 1 == components.len()) {
                (TreeEntry::Dir(sub), false) => tree_id = *sub,
                (TreeEntry::File { blob, .. }, true) => {
                    return c.get_blob(&repo(), blob).map_err(|e| e.to_string());
                }
                _ => return Ok(None),
            }
        }
        Ok(None)
    }

    fn read_step(&mut self) -> Result<(), String> {
        if self.tips.is_empty() {
            return Ok(());
        }
        let tier = [Tier::Server, Tier::Cache, Tier::Daemon][self.rng.below(3)];
        let snap = self.rng.below(self.tips.len());
        let path = POOL[self.rng.below(POOL.len())];
        let at = self.tips[snap].id;
        let expected = self.tips[snap].files.get(path).cloned();
        match self.read(tier, &at, path) {
            Ok(got) => {
                if got != expected {
                    return Err(format!(
                        "{tier:?} returned the wrong answer for {path} at tip {snap}: got {:?}, the model has {:?}",
                        got.map(|b| String::from_utf8_lossy(&b).into_owned()),
                        expected.map(|b| String::from_utf8_lossy(&b).into_owned()),
                    ));
                }
                self.note(format!("read {tier:?} ok"));
                Ok(())
            }
            Err(e) if !self.everything_up() || self.armed => {
                self.note(format!("read {tier:?} refused"));
                let _ = e;
                Ok(())
            }
            Err(e) => Err(format!(
                "a read through {tier:?} failed with everything up: {e}"
            )),
        }
    }

    /// Everything the model knows, read back through every tier. Only when
    /// everything is up.
    fn sweep(&mut self) -> Result<(), String> {
        assert!(self.everything_up());
        self.faulty.refuse.store(0, Ordering::SeqCst);
        // main is where the model says.
        let mut c = self.take(Tier::Server)?;
        let head = c.get_ref(&repo(), &main_ref()).map_err(|e| e.to_string())?;
        if head != self.tip().map(|t| t.id) {
            return Err(format!(
                "main is {head:?}, the model's tip is {:?}",
                self.tip().map(|t| t.id)
            ));
        }
        let Some(last) = self.tip().map(|t| t.id) else {
            self.give(Tier::Server, c);
            return Ok(());
        };
        // Every earlier tip is still part of main's history.
        for snap in &self.tips {
            if !c
                .is_ancestor(&repo(), &snap.id, &last)
                .map_err(|e| e.to_string())?
            {
                return Err(format!("tip {} is no longer an ancestor of main", snap.id));
            }
        }
        // The ref log records exactly the tips that landed, in order.
        let log = c
            .ref_updates(&repo(), 0, 10_000, Duration::ZERO)
            .map_err(|e| e.to_string())?;
        let logged: Vec<ChangesetId> = log.iter().filter_map(|u| u.new).collect();
        let landed: Vec<ChangesetId> = self.tips.iter().map(|t| t.id).collect();
        if logged != landed {
            return Err(format!(
                "the ref update log has {} tips, the model landed {}",
                logged.len(),
                landed.len()
            ));
        }
        self.give(Tier::Server, c);
        // Every file at every tip reads back right through every tier.
        for tier in [Tier::Server, Tier::Cache, Tier::Daemon] {
            for i in 0..self.tips.len() {
                let id = self.tips[i].id;
                for path in POOL {
                    let got = self.read(tier, &id, path)?;
                    if got != self.tips[i].files.get(path).cloned() {
                        return Err(format!("{tier:?} is wrong about {path} at {id}"));
                    }
                }
            }
        }
        self.note("sweep ok");
        Ok(())
    }

    // -- failures ------------------------------------------------------

    fn stop_server(&mut self) {
        if let Some(server) = self.server.take() {
            server.stop_now();
            self.down_for = 1 + self.rng.below(4) as u32;
            self.forget_connections();
            self.note("server stopped");
        }
    }

    fn start_server(&mut self) {
        self.server = Some(Node::start_on(
            self.server_addr,
            Role::Server,
            Arc::clone(&self.faulty),
        ));
        self.forget_connections();
        self.note("server started");
    }

    fn restart_cache(&mut self) {
        self.cache.stop();
        self.cache = Node::start_on(
            self.cache_addr,
            Role::Cache,
            cache_handler(self.server_addr),
        );
        self.forget_connections();
        self.note("cache restarted empty");
    }

    fn restart_daemon(&mut self) {
        self.daemon.stop();
        self.daemon = Node::start_on(
            self.daemon_addr,
            Role::Daemon,
            daemon_handler(self.cache_addr, self.daemon_dir.path()),
        );
        self.forget_connections();
        self.note("daemon restarted");
    }

    fn step(&mut self) -> Result<(), String> {
        // A stopped server comes back after a few steps.
        if !self.everything_up() {
            self.down_for = self.down_for.saturating_sub(1);
            if self.down_for == 0 {
                self.start_server();
            }
        }
        let roll = self.rng.below(100);
        let result = match roll {
            0..=27 => self.guarded_write(false),
            28..=34 => self.guarded_write(true),
            35..=69 => self.read_step(),
            70..=75 => {
                self.stop_server();
                Ok(())
            }
            76..=80 => {
                self.restart_cache();
                Ok(())
            }
            81..=85 => {
                self.restart_daemon();
                Ok(())
            }
            86..=92 => {
                // Arm some refusals, then make one request that meets them.
                let n = 1 + self.rng.below(4) as u32;
                self.faulty.refuse.store(n, Ordering::SeqCst);
                self.armed = true;
                self.note(format!("server will refuse the next {n} requests"));
                if self.rng.percent(50) {
                    self.guarded_write(false)
                } else {
                    self.read_step()
                }
            }
            _ => {
                if !self.everything_up() {
                    self.start_server();
                }
                self.sweep()
            }
        };
        // Refusals last only for the step that armed them.
        self.faulty.refuse.store(0, Ordering::SeqCst);
        self.armed = false;
        result
    }

    /// A write that may fail only if the server is down or refusing, and then
    /// must leave main where it was.
    fn guarded_write(&mut self, stale: bool) -> Result<(), String> {
        let before = self.tips.len();
        let faulted = !self.everything_up() || self.armed;
        match self.write(stale) {
            Ok(()) => {
                self.note(format!("write ok ({} tips)", self.tips.len()));
                Ok(())
            }
            Err(e) if faulted => {
                assert_eq!(self.tips.len(), before);
                self.note("write refused");
                let _ = e;
                // The server may have created the changeset before refusing
                // the landing; main must not have moved. Confirm when up.
                self.faulty.refuse.store(0, Ordering::SeqCst);
                self.armed = false;
                if self.everything_up() {
                    let mut c = self.take(Tier::Server)?;
                    let head = c.get_ref(&repo(), &main_ref()).map_err(|e| e.to_string())?;
                    self.give(Tier::Server, c);
                    if head != self.tip().map(|t| t.id) {
                        return Err(format!(
                            "a refused write moved main to {head:?}, the model has {:?}",
                            self.tip().map(|t| t.id)
                        ));
                    }
                }
                Ok(())
            }
            Err(e) => Err(e),
        }
    }
}

/// Run one seed for `steps` steps, ending with a full sweep, and return the
/// trace.
fn simulate(seed: u64, steps: usize) -> Result<Vec<String>, String> {
    let mut world = World::new(seed);
    for step in 0..steps {
        world
            .step()
            .map_err(|e| format!("seed {seed}, step {step}: {e}"))?;
    }
    if !world.everything_up() {
        world.start_server();
    }
    world
        .sweep()
        .map_err(|e| format!("seed {seed}, final sweep: {e}"))?;
    Ok(world.trace)
}

fn seeds() -> Vec<u64> {
    if let Ok(one) = std::env::var("GW_SIM_SEED") {
        return vec![one.parse().expect("GW_SIM_SEED is a number")];
    }
    let n: u64 = std::env::var("GW_SIM_SEEDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(12);
    (1..=n).collect()
}

#[test]
fn the_fleet_holds_its_properties_under_random_failures() {
    let mut failures = Vec::new();
    for seed in seeds() {
        if let Err(e) = simulate(seed, 160) {
            failures.push(e);
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn the_same_seed_makes_the_same_run() {
    // This is what makes a failing seed worth reporting: it can be replayed.
    let a = simulate(7, 120).unwrap();
    let b = simulate(7, 120).unwrap();
    assert_eq!(a, b);
    assert!(a.iter().any(|l| l.starts_with("write ok")));
    // The run really did exercise failures, not just the good days.
    for event in [
        "server stopped",
        "server started",
        "cache restarted empty",
        "daemon restarted",
        "write refused",
        "sweep ok",
    ] {
        assert!(
            a.iter().any(|l| l.contains(event)),
            "no {event:?} in the run"
        );
    }
    assert!(
        a.iter()
            .any(|l| l.contains("refused") && l.starts_with("read"))
    );
    assert_ne!(a, simulate(8, 120).unwrap(), "different seeds differ");
}
