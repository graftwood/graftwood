//! The daemon: a node's shared object store, on disk, in front of a cache
//! (task 6.5, ADR 0044).

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use graftwood_client::{Client, ErrorCode};
use graftwood_core::{BlobId, Change, ChangesetId, FileMode, RepoId, RepoPath, TreeId};
use graftwood_proto::wire::{Request, encode_reply};
use graftwood_proto::{NewChangeset, ObjectService};
use graftwood_server::InMemoryServer;
use graftwood_tier::disk::DiskStore;
use graftwood_tier::store::MemoryStore;
use graftwood_tier::{CachingReader, ClientUpstream, ReadHandler, Role};

fn repo() -> RepoId {
    RepoId::new("project").unwrap()
}

type CacheReader = ReadHandler<CachingReader<Arc<ClientUpstream>>>;
type DaemonReader = ReadHandler<CachingReader<Arc<ClientUpstream>, DiskStore>>;

struct Chain {
    server: Node,
    counted: Arc<Counting<InMemoryServer>>,
    cache: Node,
    cache_handler: Arc<CacheReader>,
    daemon: Node,
    daemon_handler: Arc<DaemonReader>,
    changeset: ChangesetId,
    tree: TreeId,
    blob: BlobId,
}

fn daemon_over(cache: &Node, dir: &std::path::Path, disk: u64) -> (Node, Arc<DaemonReader>) {
    let up = upstream(Role::Daemon, cache.addr).unwrap();
    let store = DiskStore::open(dir, disk, 1 << 20, Duration::from_secs(60)).unwrap();
    let handler = Arc::new(ReadHandler::new(CachingReader::new(up, store)));
    (Node::start(Role::Daemon, Arc::clone(&handler)), handler)
}

fn chain(dir: &std::path::Path) -> Chain {
    let backing = InMemoryServer::in_memory();
    let mut changes = Vec::new();
    let mut blob = None;
    for (path, text) in [("README.md", "readme\n"), ("src/lib.rs", "lib\n")] {
        let id = backing
            .upload_blob(&repo(), text.as_bytes().to_vec())
            .unwrap();
        blob.get_or_insert(id);
        changes.push(Change::Upsert {
            path: RepoPath::new(path).unwrap(),
            blob: id,
            mode: FileMode::Regular,
        });
    }
    let created = backing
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
        .unwrap();
    let tree = backing
        .get_root_tree(&repo(), &created.id)
        .unwrap()
        .unwrap();
    let counted = Arc::new(Counting::new(backing));
    let server = Node::start(Role::Server, Arc::clone(&counted));
    let cache_handler = Arc::new(ReadHandler::new(CachingReader::new(
        upstream(Role::Cache, server.addr).unwrap(),
        MemoryStore::new(8 << 20, Duration::from_secs(60)),
    )));
    let cache = Node::start(Role::Cache, Arc::clone(&cache_handler));
    let (daemon, daemon_handler) = daemon_over(&cache, dir, 8 << 20);
    Chain {
        server,
        counted,
        cache,
        cache_handler,
        daemon,
        daemon_handler,
        changeset: created.id,
        tree,
        blob: blob.unwrap(),
    }
}

fn ask(client: &mut Client, request: Request) -> Vec<u8> {
    match client.call(request) {
        Ok(response) => encode_reply(1, &Ok(response)),
        Err(graftwood_client::ClientError::Server(e)) => encode_reply(1, &Err(e)),
        Err(other) => panic!("{other}"),
    }
}

fn reads(c: &Chain) -> [Request; 4] {
    [
        Request::GetChangeset {
            repo: repo(),
            id: c.changeset,
        },
        Request::GetRootTree {
            repo: repo(),
            changeset: c.changeset,
        },
        Request::GetTree {
            repo: repo(),
            id: c.tree,
        },
        Request::GetBlob {
            repo: repo(),
            id: c.blob,
        },
    ]
}

#[test]
fn all_three_tiers_answer_with_the_same_bytes_and_each_asks_only_once() {
    let dir = tempfile::tempdir().unwrap();
    let c = chain(dir.path());
    let requests = reads(&c);
    let from_server: Vec<Vec<u8>> = requests
        .iter()
        .map(|r| ask(&mut c.server.client(), r.clone()))
        .collect();
    let base = c.counted.object_requests();

    let mut d = c.daemon.client();
    let from_daemon: Vec<Vec<u8>> = requests.iter().map(|r| ask(&mut d, r.clone())).collect();
    assert_eq!(
        from_daemon, from_server,
        "the daemon sends what the server does"
    );
    assert_eq!(
        c.counted.object_requests() - base,
        4,
        "the server was asked once for each"
    );

    for _ in 0..3 {
        let again: Vec<Vec<u8>> = requests.iter().map(|r| ask(&mut d, r.clone())).collect();
        assert_eq!(again, from_server);
    }
    assert_eq!(c.counted.object_requests() - base, 4);
    assert_eq!(
        c.cache_handler.reader().counters.upstream_requests(),
        4,
        "the cache was asked once for each too"
    );
    assert_eq!(c.daemon_handler.reader().counters.hits(), 12);
}

#[test]
fn what_one_job_fetched_another_gets_from_the_node() {
    let dir = tempfile::tempdir().unwrap();
    let c = chain(dir.path());
    let requests = reads(&c);
    // Ten "jobs", each with its own connection, read the same revision.
    for _ in 0..10 {
        let mut job = c.daemon.client();
        for r in &requests {
            ask(&mut job, r.clone());
        }
    }
    assert_eq!(c.counted.object_requests(), 4);
    assert_eq!(c.cache_handler.reader().counters.upstream_requests(), 4);
}

#[test]
fn the_store_survives_a_restart_and_serves_with_nothing_above() {
    let dir = tempfile::tempdir().unwrap();
    let mut c = chain(dir.path());
    let requests = reads(&c);
    let first: Vec<Vec<u8>> = {
        let mut d = c.daemon.client();
        requests.iter().map(|r| ask(&mut d, r.clone())).collect()
    };
    c.daemon.stop();
    c.cache.stop();
    c.server.stop();

    // A new daemon on the same directory, with no cache and no server.
    let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = dead.local_addr().unwrap();
    drop(dead);
    let up = upstream(Role::Daemon, addr).unwrap();
    let store = DiskStore::open(dir.path(), 8 << 20, 1 << 20, Duration::from_secs(60)).unwrap();
    let again = Node::start(
        Role::Daemon,
        Arc::new(ReadHandler::new(CachingReader::new(up, store))),
    );
    let mut d = again.client();
    // Trees and blobs, which are on disk, are served as they were.
    assert_eq!(ask(&mut d, requests[2].clone()), first[2]);
    assert_eq!(ask(&mut d, requests[3].clone()), first[3]);
    // Changesets are kept in memory only, so they need the tier above.
    let err = d.call(requests[0].clone()).unwrap_err();
    assert_eq!(err.code(), Some(ErrorCode::Unavailable));
    d.ping().unwrap();
}

#[test]
fn a_damaged_file_is_not_served_and_is_fetched_again() {
    let dir = tempfile::tempdir().unwrap();
    let c = chain(dir.path());
    let blob_request = reads(&c)[3].clone();
    let mut d = c.daemon.client();
    let good = ask(&mut d, blob_request.clone());

    // Damage every stored blob.
    let mut damaged = 0;
    for shard in std::fs::read_dir(dir.path().join("blobs")).unwrap() {
        for file in std::fs::read_dir(shard.unwrap().path()).unwrap() {
            let path = file.unwrap().path();
            let mut bytes = std::fs::read(&path).unwrap();
            let last = bytes.len() - 1;
            bytes[last] ^= 0xff;
            std::fs::write(&path, bytes).unwrap();
            damaged += 1;
        }
    }
    assert!(damaged > 0);
    let before = c.cache_handler.reader().counters.hits()
        + c.cache_handler.reader().counters.upstream_requests();
    assert_eq!(
        ask(&mut d, blob_request),
        good,
        "the right bytes, not the damaged ones"
    );
    let after = c.cache_handler.reader().counters.hits()
        + c.cache_handler.reader().counters.upstream_requests();
    assert_eq!(after, before + 1, "it went back up for them");
    assert_eq!(c.daemon_handler.reader().store().disk().stats().corrupt, 1);
}

#[test]
fn the_disk_bound_holds() {
    let dir = tempfile::tempdir().unwrap();
    let backing = InMemoryServer::in_memory();
    let ids: Vec<BlobId> = (0..200u32)
        .map(|i| {
            let mut state = u64::from(i) + 1;
            let bytes: Vec<u8> = (0..2000)
                .map(|_| {
                    state = state
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    (state >> 56) as u8
                })
                .collect();
            backing.upload_blob(&repo(), bytes).unwrap()
        })
        .collect();
    let server = Node::start(Role::Server, Arc::new(backing));
    let cache = Node::start(
        Role::Cache,
        Arc::new(ReadHandler::new(CachingReader::new(
            upstream(Role::Cache, server.addr).unwrap(),
            MemoryStore::new(8 << 20, Duration::from_secs(60)),
        ))),
    );
    let (daemon, handler) = daemon_over(&cache, dir.path(), 100_000);
    let mut d = daemon.client();
    for id in &ids {
        assert!(d.get_blob(&repo(), id).unwrap().is_some());
    }
    let stats = handler.reader().store().disk().stats();
    assert!(stats.bytes <= 100_000, "{stats:?}");
    assert!(stats.evictions > 100, "{stats:?}");
}
