//! A client reads through the daemon, then the cache, then the server, and
//! moves outward when a tier is gone or wrong (task 6.9, ADR 0046).

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use graftwood_client::cache::DiskCache;
use graftwood_client::fetch::{ObjectSource, Remote};
use graftwood_client::tiers::Fallback;
use graftwood_client::{Client, Options};
use graftwood_core::{BlobId, Change, ChangesetId, FileMode, RepoId, RepoPath};
use graftwood_net::Handler;
use graftwood_proto::NewChangeset;
use graftwood_proto::wire::{Reply, Request, Response};
use graftwood_server::InMemoryServer;
use graftwood_tier::store::MemoryStore;
use graftwood_tier::{CachingReader, ReadHandler, Role};

fn repo() -> RepoId {
    RepoId::new("project").unwrap()
}

/// A daemon that sends damaged blobs.
struct Lying<H>(H);

impl<H: Handler> Handler for Lying<H> {
    fn handle(&self, request: Request) -> Reply {
        match self.0.handle(request)? {
            Response::Blob(Some(mut frame)) => {
                let last = frame.len() - 1;
                frame[last] ^= 0xff;
                Ok(Response::Blob(Some(frame)))
            }
            other => Ok(other),
        }
    }
}

fn tier_over<H: Handler>(
    role: Role,
    up: &Node,
    handler: impl FnOnce(Arc<graftwood_tier::ClientUpstream>) -> H,
) -> Node {
    let upstream = upstream(role, up.addr).unwrap();
    Node::start(role, Arc::new(handler(upstream)))
}

fn reading_handler(
    up: Arc<graftwood_tier::ClientUpstream>,
) -> ReadHandler<CachingReader<Arc<graftwood_tier::ClientUpstream>>> {
    ReadHandler::new(CachingReader::new(
        up,
        MemoryStore::new(8 << 20, Duration::from_secs(60)),
    ))
}

struct World {
    server: Node,
    counted: Arc<Counting<InMemoryServer>>,
    cache: Option<Node>,
    daemon: Option<Node>,
    blob: BlobId,
    changeset: ChangesetId,
}

fn world(lying_daemon: bool) -> World {
    let backing = InMemoryServer::in_memory();
    let blob = backing
        .upload_blob(&repo(), b"the same everywhere".to_vec())
        .unwrap();
    let changeset = backing
        .create_changeset(
            &repo(),
            NewChangeset {
                parents: vec![],
                changes: vec![Change::Upsert {
                    path: RepoPath::new("a/b.txt").unwrap(),
                    blob,
                    mode: FileMode::Regular,
                }],
                author: "t".into(),
                message: "m".into(),
                timestamp_secs: 1,
            },
        )
        .unwrap()
        .id;
    let counted = Arc::new(Counting::new(backing));
    let server = Node::start(Role::Server, Arc::clone(&counted));
    let cache = tier_over(Role::Cache, &server, reading_handler);
    let daemon = if lying_daemon {
        tier_over(Role::Daemon, &cache, |up| Lying(reading_handler(up)))
    } else {
        tier_over(Role::Daemon, &cache, reading_handler)
    };
    World {
        server,
        counted,
        cache: Some(cache),
        daemon: Some(daemon),
        blob,
        changeset,
    }
}

fn client(w: &World, cooldown: Duration) -> Fallback<Client> {
    let addrs = [
        w.daemon.as_ref().unwrap().addr,
        w.cache.as_ref().unwrap().addr,
        w.server.addr,
    ];
    Fallback::new(
        vec!["daemon".into(), "cache".into(), "server".into()],
        move |i| Client::connect_tcp(addrs[i], &Options::default()),
    )
    .with_cooldown(cooldown)
}

fn read(f: &mut Fallback<Client>, w: &World) -> Vec<u8> {
    f.blob(&repo(), &w.blob).unwrap().unwrap().1.into_content()
}

#[test]
fn reads_come_from_the_nearest_tier_and_the_server_sees_one_request() {
    let w = world(false);
    let mut f = client(&w, Duration::from_millis(100));
    for _ in 0..10 {
        assert_eq!(read(&mut f, &w), b"the same everywhere");
    }
    let stats = f.stats();
    assert_eq!(stats[0].served, 10);
    assert_eq!((stats[1].served, stats[2].served), (0, 0));
    assert_eq!(w.counted.object_requests(), 1);
}

#[test]
fn losing_the_daemon_then_the_cache_moves_reads_outward_and_recovery_moves_them_back() {
    let mut w = world(false);
    let mut f = client(&w, Duration::from_millis(200));
    read(&mut f, &w);

    // The daemon dies: the cache serves.
    let daemon_addr = w.daemon.as_ref().unwrap().addr;
    w.daemon.take().unwrap().stop_now();
    assert_eq!(read(&mut f, &w), b"the same everywhere");
    assert_eq!(f.stats()[1].served, 1);

    // Then the cache: the server serves, and is asked for what it is asked.
    let before = w.counted.object_requests();
    w.cache.take().unwrap().stop_now();
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(read(&mut f, &w), b"the same everywhere");
    assert_eq!(f.stats()[2].served, 1);
    assert_eq!(w.counted.object_requests(), before + 1);

    // The daemon comes back on its address, over a fresh cache.
    let cache = tier_over(Role::Cache, &w.server, reading_handler);
    let daemon = Node::start_on(
        daemon_addr,
        Role::Daemon,
        Arc::new(reading_handler(upstream(Role::Daemon, cache.addr).unwrap())),
    );
    w.cache = Some(cache);
    w.daemon = Some(daemon);
    std::thread::sleep(Duration::from_millis(250));
    assert_eq!(read(&mut f, &w), b"the same everywhere");
    assert_eq!(f.stats()[0].served, 2, "back to the nearest tier");
}

#[test]
fn a_tier_that_sends_damaged_data_is_not_believed_and_the_read_moves_on() {
    let w = world(true);
    let mut f = client(&w, Duration::from_millis(100));
    assert_eq!(read(&mut f, &w), b"the same everywhere");
    let stats = f.stats();
    assert_eq!(
        stats[0].failed, 1,
        "the daemon's answer failed verification"
    );
    assert_eq!(stats[1].served, 1);
}

#[test]
fn an_object_the_cache_just_learned_does_not_exist_is_still_found_at_the_server() {
    let w = world(false);
    let mut f = client(&w, Duration::from_millis(100));
    let late = BlobId::of(b"uploaded after the tiers looked");
    // The daemon, and through it the cache, note that it does not exist.
    let mut direct = w.daemon.as_ref().unwrap().client();
    assert_eq!(direct.get_blob(&repo(), &late).unwrap(), None);
    assert_eq!(direct.get_blob(&repo(), &late).unwrap(), None);
    // Then it is uploaded to the server.
    w.counted
        .inner
        .upload_blob(&repo(), b"uploaded after the tiers looked".to_vec())
        .unwrap();
    // Both tiers still believe their notes, but a read through them all
    // checks with the server before saying there is nothing.
    assert_eq!(direct.get_blob(&repo(), &late).unwrap(), None);
    assert!(f.blob(&repo(), &late).unwrap().is_some());
    assert_eq!(f.stats()[0].absent, 1);
    // Absent everywhere is absent.
    assert!(f.blob(&repo(), &BlobId::of(b"nothing")).unwrap().is_none());
}

#[test]
fn a_remote_over_the_tiers_fetches_verifies_and_caches_like_one_over_the_server() {
    let w = world(false);
    let dir = tempfile::tempdir().unwrap();
    let cache = DiskCache::open(dir.path(), 1 << 20).unwrap();
    let mut f = client(&w, Duration::from_millis(100));
    let mut remote = Remote::new(&mut f, &cache, repo());
    let root = remote.root_tree(&w.changeset).unwrap();
    let tree = remote.tree(&root).unwrap();
    assert_eq!(tree.len(), 1);
    assert_eq!(
        remote.blob(&w.blob).unwrap().content(),
        b"the same everywhere"
    );
    assert!(
        cache.contains_blob(&w.blob),
        "kept in the client's own cache"
    );
    let _ = &w.server;
}
