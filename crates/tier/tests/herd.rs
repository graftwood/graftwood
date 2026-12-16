//! Many clients wanting the same thing at once cost the server one request
//! (task 6.3, ADR 0043).

mod common;

use std::sync::{Arc, Barrier};
use std::time::Duration;

use common::*;
use graftwood_client::{Client, ErrorCode};
use graftwood_core::{BlobId, RepoId};
use graftwood_proto::wire::Request;
use graftwood_server::InMemoryServer;
use graftwood_tier::store::MemoryStore;
use graftwood_tier::{CachingReader, ClientUpstream, ReadHandler, Role};

fn repo() -> RepoId {
    RepoId::new("project").unwrap()
}

struct World {
    server: Node,
    counted: Arc<Counting<InMemoryServer>>,
    cache: Node,
    reader: Arc<ReadHandler<CachingReader<Arc<ClientUpstream>>>>,
    blobs: Vec<BlobId>,
}

fn world(objects: usize, max_in_flight: usize, upstream_connections: usize) -> World {
    let backing = InMemoryServer::in_memory();
    let blobs: Vec<BlobId> = (0..objects)
        .map(|i| {
            backing
                .upload_blob(&repo(), format!("object number {i}").into_bytes())
                .unwrap()
        })
        .collect();
    let counted = Arc::new(Counting::new(backing));
    let server = Node::start(Role::Server, Arc::clone(&counted));
    let up = ClientUpstream::connect(graftwood_tier::UpstreamConfig {
        role: Role::Cache,
        addr: graftwood_client::config::ServerAddr::Tcp(server.addr.to_string()),
        ca_pem: None,
        token: None,
        max_connections: upstream_connections,
        retry: graftwood_client::pool::RetryPolicy {
            attempts: 2,
            first_pause: Duration::from_millis(1),
            longest_pause: Duration::from_millis(2),
        },
        timeout: Duration::from_secs(10),
    })
    .unwrap();
    let reader = Arc::new(ReadHandler::new(CachingReader::with_limit(
        up,
        MemoryStore::new(64 << 20, Duration::from_secs(60)),
        max_in_flight,
    )));
    let cache = Node::start(Role::Cache, Arc::clone(&reader));
    World {
        server,
        counted,
        cache,
        reader,
        blobs,
    }
}

/// Run `clients` threads, each with its own connection, all starting together.
fn together<T: Send + 'static>(
    cache: &Node,
    clients: usize,
    work: impl Fn(usize, &mut Client) -> T + Send + Sync + 'static,
) -> Vec<T> {
    let barrier = Arc::new(Barrier::new(clients));
    let work = Arc::new(work);
    let handles: Vec<_> = (0..clients)
        .map(|i| {
            let (barrier, work, mut client) =
                (Arc::clone(&barrier), Arc::clone(&work), cache.client());
            std::thread::spawn(move || {
                barrier.wait();
                work(i, &mut client)
            })
        })
        .collect();
    handles.into_iter().map(|h| h.join().unwrap()).collect()
}

#[test]
fn two_hundred_clients_wanting_one_object_cost_the_server_one_request() {
    let w = world(1, 256, 8);
    w.counted.set_delay(Duration::from_millis(400));
    let id = w.blobs[0];
    let answers = together(&w.cache, 200, move |_, c| {
        c.get_blob(&repo(), &id).unwrap().unwrap()
    });
    assert!(answers.iter().all(|a| a == b"object number 0"));
    assert_eq!(
        w.counted.object_requests(),
        1,
        "one request for two hundred askers"
    );
    let counters = &w.reader.reader().counters;
    assert_eq!(counters.upstream_requests(), 1);
    assert_eq!(
        counters.coalesced() + counters.hits(),
        199,
        "everyone else waited or hit"
    );
    assert!(
        counters.coalesced() > 100,
        "most of them arrived while it was being fetched: {}",
        counters.coalesced()
    );
}

#[test]
fn many_clients_wanting_many_objects_cost_one_request_per_object() {
    let w = world(40, 256, 8);
    w.counted.set_delay(Duration::from_millis(100));
    let blobs = w.blobs.clone();
    let answers = together(&w.cache, 160, move |i, c| {
        // Four clients per object, all at once.
        let id = blobs[i % 40];
        (i % 40, c.get_blob(&repo(), &id).unwrap().unwrap())
    });
    for (n, content) in answers {
        assert_eq!(content, format!("object number {n}").into_bytes());
    }
    assert_eq!(w.counted.object_requests(), 40, "exactly one per object");
}

#[test]
fn during_an_outage_a_herd_gets_unavailable_and_the_server_sees_nothing() {
    let mut w = world(1, 256, 8);
    w.server.stop();
    let before = w.counted.total();
    let id = w.blobs[0];
    let answers = together(&w.cache, 100, move |_, c| {
        c.get_blob(&repo(), &id).unwrap_err().code()
    });
    assert!(
        answers
            .iter()
            .all(|code| *code == Some(ErrorCode::Unavailable)),
        "{answers:?}"
    );
    assert_eq!(
        w.counted.total(),
        before,
        "nothing reached the stopped server"
    );
    // And the cache, which is fine, answers pings throughout.
    w.cache.client().ping().unwrap();
    let counters = &w.reader.reader().counters;
    assert!(
        counters.upstream_requests() < 100,
        "the herd shared its failures: {}",
        counters.upstream_requests()
    );
}

#[test]
fn a_surge_of_different_objects_is_limited_and_the_excess_is_told_to_retry() {
    // At most 2 connections upstream and 4 fetches under way, with a slow
    // server and 40 different objects wanted at once.
    let w = world(40, 4, 2);
    w.counted.set_delay(Duration::from_millis(250));
    let blobs = w.blobs.clone();
    let outcomes = together(&w.cache, 40, move |i, c| {
        match c.get_blob(&repo(), &blobs[i]) {
            Ok(Some(content)) => Ok((i, content)),
            Ok(None) => panic!("the object exists"),
            Err(e) => Err(e.code()),
        }
    });
    let (served, shed): (Vec<_>, Vec<_>) = outcomes.into_iter().partition(Result::is_ok);
    assert!(!served.is_empty(), "some were served");
    assert!(
        !shed.is_empty(),
        "the excess was refused rather than queued without limit"
    );
    assert!(
        shed.iter().all(|r| *r == Err(Some(ErrorCode::Unavailable))),
        "{shed:?}"
    );
    for (i, content) in served.into_iter().map(Result::unwrap) {
        assert_eq!(content, format!("object number {i}").into_bytes());
    }
    assert!(
        w.counted.peak() <= 2,
        "the server never had more than the 2 upstream connections: {}",
        w.counted.peak()
    );
    assert_eq!(w.reader.reader().counters.shed() as usize, shed.len());

    // Once the surge is over, the same requests succeed.
    w.counted.set_delay(Duration::ZERO);
    let mut c = w.cache.client();
    for (i, id) in w.blobs.iter().enumerate() {
        assert_eq!(
            c.get_blob(&repo(), id).unwrap().unwrap(),
            format!("object number {i}").into_bytes()
        );
    }
}

#[test]
fn a_missing_object_asked_for_by_a_herd_is_one_request_and_then_none() {
    let w = world(0, 256, 8);
    w.counted.set_delay(Duration::from_millis(200));
    let ghost = BlobId::from_bytes([3; 32]);
    let answers = together(&w.cache, 60, move |_, c| {
        c.get_blob(&repo(), &ghost).unwrap()
    });
    assert!(answers.iter().all(Option::is_none));
    assert_eq!(w.counted.object_requests(), 1);
    // And it keeps being one, not one per client, afterwards.
    let more = together(&w.cache, 60, move |_, c| {
        c.call(Request::GetBlob {
            repo: repo(),
            id: ghost,
        })
        .is_ok()
    });
    assert!(more.into_iter().all(|ok| ok));
    assert_eq!(w.counted.object_requests(), 1);
}
