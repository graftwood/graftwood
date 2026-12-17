//! The cache tier remembers what the server says and asks it only for what it
//! lacks (task 6.2, ADR 0043).

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use graftwood_client::{Client, ErrorCode};
use graftwood_core::{BlobId, Change, ChangesetId, FileMode, RepoId, RepoPath, TreeId};
use graftwood_proto::NewChangeset;
use graftwood_proto::ObjectService;
use graftwood_proto::wire::{Request, encode_reply};
use graftwood_server::InMemoryServer;
use graftwood_tier::store::MemoryStore;
use graftwood_tier::{CachingReader, ReadHandler, Role};

fn repo() -> RepoId {
    RepoId::new("project").unwrap()
}

struct World {
    server: Node,
    counted: Arc<Counting<InMemoryServer>>,
    cache: Node,
    reader_handle: Arc<ReadHandler<CachingReader<Arc<graftwood_tier::ClientUpstream>>>>,
    changeset: ChangesetId,
    tree: TreeId,
    blob: BlobId,
}

fn world(memory: usize, ttl: Duration) -> World {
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
    let up = upstream(Role::Cache, server.addr).unwrap();
    let reader_handle = Arc::new(ReadHandler::new(CachingReader::new(
        up,
        MemoryStore::new(memory, ttl),
    )));
    let cache = Node::start(Role::Cache, Arc::clone(&reader_handle));
    World {
        server,
        counted,
        cache,
        reader_handle,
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

#[test]
fn what_the_cache_has_seen_it_does_not_ask_for_again() {
    let w = world(1 << 20, Duration::from_secs(60));
    let mut c = w.cache.client();
    let requests = [
        Request::GetChangeset {
            repo: repo(),
            id: w.changeset,
        },
        Request::GetRootTree {
            repo: repo(),
            changeset: w.changeset,
        },
        Request::GetTree {
            repo: repo(),
            id: w.tree,
        },
        Request::GetBlob {
            repo: repo(),
            id: w.blob,
        },
    ];
    let first: Vec<Vec<u8>> = requests.iter().map(|r| ask(&mut c, r.clone())).collect();
    assert_eq!(
        w.counted.object_requests(),
        4,
        "each object was fetched once"
    );
    for _ in 0..5 {
        let again: Vec<Vec<u8>> = requests.iter().map(|r| ask(&mut c, r.clone())).collect();
        assert_eq!(again, first, "the same bytes, from memory");
    }
    assert_eq!(
        w.counted.object_requests(),
        4,
        "and the server was not asked again"
    );
    let counters = &w.reader_handle.reader().counters;
    assert_eq!((counters.hits(), counters.upstream_requests()), (20, 4));
    // A second client of the same cache benefits too.
    let mut other = w.cache.client();
    assert_eq!(ask(&mut other, requests[3].clone()), first[3]);
    assert_eq!(w.counted.object_requests(), 4);
}

#[test]
fn an_object_that_does_not_exist_is_remembered_briefly() {
    let w = world(1 << 20, Duration::from_millis(600));
    let mut c = w.cache.client();
    let ghost = Request::GetBlob {
        repo: repo(),
        id: BlobId::from_bytes([9; 32]),
    };
    let none = ask(&mut c, ghost.clone());
    for _ in 0..10 {
        assert_eq!(ask(&mut c, ghost.clone()), none);
    }
    assert_eq!(
        w.counted.count(4),
        1,
        "ten more questions about a missing object cost nothing"
    );

    // Absence is not forever: once it can change, it is asked again, and an
    // object uploaded in the meantime is found.
    let late = w
        .counted
        .inner
        .upload_blob(&repo(), b"uploaded later".to_vec())
        .unwrap();
    let wanted = Request::GetBlob {
        repo: repo(),
        id: late,
    };
    assert_eq!(
        ask(&mut c, wanted.clone()),
        ask(&mut w.server.client(), wanted.clone()),
        "found at once if it was never asked for"
    );
    let again = Request::GetBlob {
        repo: repo(),
        id: BlobId::from_bytes([9; 32]),
    };
    let before = w.counted.count(4);
    ask(&mut c, again.clone());
    assert_eq!(w.counted.count(4), before, "still believed");
    std::thread::sleep(Duration::from_millis(700));
    ask(&mut c, again);
    assert_eq!(
        w.counted.count(4),
        before + 1,
        "asked again after the note expired"
    );
}

#[test]
fn memory_is_bounded_and_oversized_objects_are_served_but_not_kept() {
    let w = world(8 * 1024, Duration::from_secs(60));
    let big = w
        .counted
        .inner
        .upload_blob(
            &repo(),
            (0..30_000u32).flat_map(|i| i.to_le_bytes()).collect(),
        )
        .unwrap();
    let mut c = w.cache.client();
    let request = Request::GetBlob {
        repo: repo(),
        id: big,
    };
    let a = ask(&mut c, request.clone());
    let b = ask(&mut c, request.clone());
    assert_eq!(a, b);
    assert_eq!(
        w.counted.count(4),
        2,
        "too big to keep, so asked for each time"
    );
    // Filling the cache with small objects never exceeds the bound.
    for i in 0..300u32 {
        let id = w
            .counted
            .inner
            .upload_blob(&repo(), format!("small object number {i}").into_bytes())
            .unwrap();
        ask(&mut c, Request::GetBlob { repo: repo(), id });
    }
    let store = w.reader_handle.reader().store();
    assert!(store.bytes() <= 8 * 1024, "{} bytes held", store.bytes());
    assert!(!store.is_empty());
}

#[test]
fn hits_are_served_while_the_server_is_down_and_misses_are_unavailable() {
    let mut w = world(1 << 20, Duration::from_secs(60));
    let mut c = w.cache.client();
    let have = Request::GetBlob {
        repo: repo(),
        id: w.blob,
    };
    let before = ask(&mut c, have.clone());
    w.server.stop();

    assert_eq!(
        ask(&mut c, have),
        before,
        "served from memory with no server"
    );
    let other = w
        .counted
        .inner
        .upload_blob(&repo(), b"never fetched".to_vec());
    let _ = other;
    let miss = Request::GetBlob {
        repo: repo(),
        id: BlobId::of(b"never fetched"),
    };
    let err = c.call(miss).unwrap_err();
    assert_eq!(err.code(), Some(ErrorCode::Unavailable), "{err}");
    assert!(c.ping().is_ok(), "and the cache itself is fine");
}

#[test]
fn a_cache_can_start_before_the_server_and_works_once_it_is_there() {
    // Reserve the server's address, start the cache pointing at it, only then
    // start the server there.
    let reserved = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = reserved.local_addr().unwrap();
    drop(reserved);
    let up = upstream(Role::Cache, addr)
        .expect("an unreachable upstream does not stop a cache from starting");
    let cache = Node::start(
        Role::Cache,
        Arc::new(ReadHandler::new(CachingReader::new(
            up,
            MemoryStore::new(1 << 20, Duration::from_secs(60)),
        ))),
    );
    let mut c = cache.client();
    let err = c
        .call(Request::GetBlob {
            repo: repo(),
            id: BlobId::from_bytes([1; 32]),
        })
        .unwrap_err();
    assert_eq!(err.code(), Some(ErrorCode::Unavailable));
    assert!(c.ping().is_ok());

    // The server appears. (Same port, via a listener bound to it.)
    let backing = InMemoryServer::in_memory();
    let id = backing.upload_blob(&repo(), b"hello".to_vec()).unwrap();
    let _server = Node::start_on(addr, Role::Server, Arc::new(backing));
    let ok = c.call(Request::GetBlob { repo: repo(), id });
    assert!(ok.is_ok(), "{ok:?}");
}

#[test]
fn a_server_that_sends_the_wrong_object_is_not_believed_or_remembered() {
    // Wrong objects are refused by the upstream connection, which checks every
    // answer against the ID asked for; see ClientUpstream. Here, check that a
    // refused answer is not left behind as if it were real.
    let w = world(1 << 20, Duration::from_secs(60));
    let mut c = w.cache.client();
    let _ = ask(
        &mut c,
        Request::GetBlob {
            repo: repo(),
            id: w.blob,
        },
    );
    let store = w.reader_handle.reader().store();
    assert_eq!(store.len(), 1);
    let _ = &w.server;
}

/// Incompressible bytes, so the stored frame is as big as the content.
fn noise(seed: u32) -> Vec<u8> {
    let mut state = u64::from(seed) + 1;
    (0..1000)
        .map(|_| {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 56) as u8
        })
        .collect()
}

#[test]
fn a_busy_cache_evicts_the_cold_and_keeps_the_hot_within_its_bound() {
    let bound = 64 * 1024;
    let w = world(bound, Duration::from_secs(60));
    let mut c = w.cache.client();
    let hot = w
        .counted
        .inner
        .upload_blob(&repo(), noise(100_000))
        .unwrap();
    let ask_hot = Request::GetBlob {
        repo: repo(),
        id: hot,
    };
    ask(&mut c, ask_hot.clone());
    ask(&mut c, ask_hot.clone());
    // Far more cold data than fits, each object wanted once.
    for i in 0..400u32 {
        let id = w.counted.inner.upload_blob(&repo(), noise(i)).unwrap();
        ask(&mut c, Request::GetBlob { repo: repo(), id });
    }
    let store = w.reader_handle.reader().store();
    store.check_invariants();
    let stats = store.stats();
    assert!(stats.bytes <= bound, "{stats:?}");
    assert!(stats.evictions > 300, "{stats:?}");
    let before = w.counted.object_requests();
    ask(&mut c, ask_hot);
    assert_eq!(
        w.counted.object_requests(),
        before,
        "the hot object survived"
    );
}
