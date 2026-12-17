//! Failure domains are isolated: a cache outage, and the cold start after it,
//! must not overwhelm the server (task 6.8, ADR 0046).
//!
//! The setup is a small fleet: a server, one cache, and eight nodes each with
//! a daemon, every daemon with jobs reading the same revision, and the server
//! counting every request that reaches it.

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant};

use common::*;
use graftwood_client::{Client, ErrorCode};
use graftwood_core::{BlobId, Change, ChangesetId, FileMode, RepoId, RepoPath, TreeEntry, TreeId};
use graftwood_proto::{NewChangeset, ObjectService};
use graftwood_server::InMemoryServer;
use graftwood_tier::disk::DiskStore;
use graftwood_tier::store::MemoryStore;
use graftwood_tier::{CachingReader, ClientUpstream, ReadHandler, Role};

fn repo() -> RepoId {
    RepoId::new("project").unwrap()
}

struct Revision {
    changeset: ChangesetId,
    trees: Vec<TreeId>,
    blobs: Vec<BlobId>,
}

impl Revision {
    fn objects(&self) -> usize {
        2 + self.trees.len() + self.blobs.len()
    }
}

fn revision(backing: &InMemoryServer, files: usize) -> Revision {
    let mut changes = Vec::new();
    let mut blobs = Vec::new();
    for i in 0..files {
        let id = backing
            .upload_blob(&repo(), format!("file {i}").into_bytes())
            .unwrap();
        blobs.push(id);
        changes.push(Change::Upsert {
            path: RepoPath::new(&format!("d{}/f{i}.txt", i % 4)).unwrap(),
            blob: id,
            mode: FileMode::Regular,
        });
    }
    let changeset = backing
        .create_changeset(
            &repo(),
            NewChangeset {
                parents: vec![],
                changes,
                author: "t".into(),
                message: "m".into(),
                timestamp_secs: 1,
            },
        )
        .unwrap()
        .id;
    let root = backing.get_root_tree(&repo(), &changeset).unwrap().unwrap();
    let mut trees = vec![root];
    for (_, entry) in backing.get_tree(&repo(), &root).unwrap().unwrap().iter() {
        if let TreeEntry::Dir(id) = entry {
            trees.push(*id);
        }
    }
    Revision {
        changeset,
        trees,
        blobs,
    }
}

/// One job: the whole revision. Errors are returned, not unwrapped.
fn job(client: &mut Client, r: &Revision) -> Result<(), graftwood_client::ClientError> {
    client.get_changeset(&repo(), &r.changeset)?;
    client.get_root_tree(&repo(), &r.changeset)?;
    for t in &r.trees {
        client.get_tree(&repo(), t)?;
    }
    for b in &r.blobs {
        client.get_blob(&repo(), b)?;
    }
    Ok(())
}

struct Fleet {
    server: Node,
    counted: Arc<Counting<InMemoryServer>>,
    cache: Option<Node>,
    cache_addr: std::net::SocketAddr,
    daemons: Vec<Node>,
    _dirs: Vec<tempfile::TempDir>,
    revision: Revision,
}

fn cache_handler(server: &Node) -> Arc<impl graftwood_net::Handler> {
    Arc::new(ReadHandler::new(CachingReader::new(
        upstream(Role::Cache, server.addr).unwrap(),
        MemoryStore::new(32 << 20, Duration::from_secs(60)),
    )))
}

fn fleet(daemons: usize, files: usize) -> Fleet {
    let backing = InMemoryServer::in_memory();
    let revision = revision(&backing, files);
    let counted = Arc::new(Counting::new(backing));
    let server = Node::start(Role::Server, Arc::clone(&counted));
    let cache = Node::start(Role::Cache, cache_handler(&server));
    let cache_addr = cache.addr;
    let mut dirs = Vec::new();
    let mut nodes = Vec::new();
    for _ in 0..daemons {
        let dir = tempfile::tempdir().unwrap();
        let handler: Arc<ReadHandler<CachingReader<Arc<ClientUpstream>, DiskStore>>> =
            Arc::new(ReadHandler::new(CachingReader::new(
                upstream(Role::Daemon, cache_addr).unwrap(),
                DiskStore::open(dir.path(), 64 << 20, 1 << 20, Duration::from_secs(60)).unwrap(),
            )));
        nodes.push(Node::start(Role::Daemon, handler));
        dirs.push(dir);
    }
    Fleet {
        server,
        counted,
        cache: Some(cache),
        cache_addr,
        daemons: nodes,
        _dirs: dirs,
        revision,
    }
}

/// Run `jobs_each` jobs from each of `threads` threads per daemon, all at
/// once, and return how many jobs succeeded and how many failed.
fn hammer(f: &Fleet, threads: usize, jobs_each: usize) -> (u64, u64) {
    let (ok, failed) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicU64::new(0)));
    let revision = Arc::new(Revision {
        changeset: f.revision.changeset,
        trees: f.revision.trees.clone(),
        blobs: f.revision.blobs.clone(),
    });
    let mut handles = Vec::new();
    for daemon in &f.daemons {
        for _ in 0..threads {
            let (ok, failed, revision) =
                (Arc::clone(&ok), Arc::clone(&failed), Arc::clone(&revision));
            let mut client = daemon.client();
            handles.push(std::thread::spawn(move || {
                for _ in 0..jobs_each {
                    match job(&mut client, &revision) {
                        Ok(()) => ok.fetch_add(1, Ordering::SeqCst),
                        Err(_) => failed.fetch_add(1, Ordering::SeqCst),
                    };
                }
            }));
        }
    }
    for h in handles {
        h.join().unwrap();
    }
    (ok.load(Ordering::SeqCst), failed.load(Ordering::SeqCst))
}

#[test]
fn a_cache_outage_sends_the_server_nothing_and_warm_nodes_carry_on() {
    let mut f = fleet(8, 30);
    // Half the fleet is warm: those daemons have read the revision already.
    for d in &f.daemons[..4] {
        job(&mut d.client(), &f.revision).unwrap();
    }
    let objects = f.revision.objects();
    assert_eq!(f.counted.object_requests() as usize, objects);
    let before = f.counted.total();

    f.cache.take().unwrap().stop_now();

    // Jobs on every node, hammering, with the cache gone.
    let started = Instant::now();
    let (ok, failed) = hammer(&f, 4, 5);
    // Warm daemons served their jobs entirely from disk; cold ones said
    // "unavailable" quickly instead of hanging or finding another way round.
    assert!(
        ok >= 4 * 4 * 5,
        "warm nodes kept working: {ok} ok, {failed} failed"
    );
    assert_eq!(ok + failed, 8 * 4 * 5);
    assert!(failed > 0, "cold nodes could not be served and said so");
    assert!(
        started.elapsed() < Duration::from_secs(20),
        "failures were fast"
    );
    assert_eq!(
        f.counted.total(),
        before,
        "not one extra request reached the server during the outage"
    );

    // And a cold daemon's error is the "try again" kind.
    let err = job(&mut f.daemons[7].client(), &f.revision).unwrap_err();
    assert_eq!(err.code(), Some(ErrorCode::Unavailable));
}

#[test]
fn a_cold_cache_restart_costs_the_server_one_request_per_object_and_never_blocks_it() {
    let mut f = fleet(8, 40);
    f.cache.take().unwrap().stop_now();
    f.counted.set_delay(Duration::from_millis(15));

    // The cache comes back cold on the same address, while every node's jobs
    // are already retrying against it.
    let cache = Node::start_on(f.cache_addr, Role::Cache, cache_handler(&f.server));
    f.cache = Some(cache);

    // While the surge runs, someone writes to the server directly.
    let stop = Arc::new(AtomicBool::new(false));
    let writer = {
        let (addr, stop) = (f.server.addr, Arc::clone(&stop));
        std::thread::spawn(move || {
            let mut c = Client::connect_tcp(addr, &graftwood_client::Options::default()).unwrap();
            let mut worst = Duration::ZERO;
            let mut n = 0u32;
            while !stop.load(Ordering::SeqCst) {
                let started = Instant::now();
                c.upload_blob(&repo(), format!("written during the surge {n}").as_bytes())
                    .unwrap();
                worst = worst.max(started.elapsed());
                n += 1;
                std::thread::sleep(Duration::from_millis(5));
            }
            (n, worst)
        })
    };

    let (ok, failed) = hammer(&f, 6, 3);
    stop.store(true, Ordering::SeqCst);
    let (writes, worst) = writer.join().unwrap();

    let objects = f.revision.objects() as u64;
    let per_object =
        f.counted.count(1) + f.counted.count(2) + f.counted.count(3) + f.counted.count(4);
    assert!(ok > 0, "{ok} ok, {failed} failed");
    assert!(
        per_object <= objects * 2,
        "{per_object} object requests reached the server for {objects} objects, from {} jobs",
        ok + failed
    );
    assert!(
        f.counted.peak() <= 4 + 1,
        "the server never saw more than the cache's 4 connections plus the writer: {}",
        f.counted.peak()
    );
    assert!(writes > 3, "the writer kept going: {writes} writes");
    assert!(
        worst < Duration::from_secs(1),
        "writes were never held up: worst {worst:?}"
    );

    // Once the dust settles every node can read the revision, from the server's one copy.
    f.counted.set_delay(Duration::ZERO);
    for d in &f.daemons {
        job(&mut d.client(), &f.revision).unwrap();
    }
    assert_eq!(
        f.counted.object_requests(),
        per_object,
        "the settled fleet cost the server nothing more"
    );
}

#[test]
fn a_daemon_cannot_go_round_a_dead_cache_to_the_server() {
    let f = fleet(1, 5);
    // The daemon's upstream, even pointed at the server, is refused by role.
    let err = upstream(Role::Daemon, f.server.addr)
        .err()
        .expect("refused");
    assert!(
        err.to_string().contains("strict") || err.to_string().contains("talks only to a cache"),
        "{err}"
    );
    assert_eq!(
        f.counted.total(),
        0,
        "and the refused handshake is not a request"
    );
    let _ = &f.daemons;
}
