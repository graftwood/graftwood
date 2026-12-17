//! A daemon warms itself from a snapshot of what its node has been reading
//! (task 6.6, ADR 0044).

mod common;

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use common::*;
use graftwood_core::{BlobId, Change, ChangesetId, FileMode, RepoId, RepoPath};
use graftwood_proto::NewChangeset;
use graftwood_server::InMemoryServer;
use graftwood_tier::disk::DiskStore;
use graftwood_tier::store::MemoryStore;
use graftwood_tier::warm::{Recording, Snapshot, WarmConfig, Warmer, warm};
use graftwood_tier::{CachingReader, ClientUpstream, ReadHandler, Role};

fn repo() -> RepoId {
    RepoId::new("project").unwrap()
}

type CacheReader = ReadHandler<CachingReader<Arc<ClientUpstream>>>;

struct Tiers {
    server: Node,
    counted: Arc<Counting<InMemoryServer>>,
    cache: Node,
    cache_handler: Arc<CacheReader>,
    revision: ChangesetId,
    blobs: Vec<BlobId>,
}

/// A revision with a few directories and `files` files of 3 KB of noise each.
fn tiers(files: usize) -> Tiers {
    let backing = InMemoryServer::in_memory();
    let mut changes = Vec::new();
    let mut blobs = Vec::new();
    for i in 0..files {
        let mut state = i as u64 + 1;
        let bytes: Vec<u8> = (0..3000)
            .map(|_| {
                state = state
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                (state >> 56) as u8
            })
            .collect();
        let id = backing.upload_blob(&repo(), bytes).unwrap();
        blobs.push(id);
        changes.push(Change::Upsert {
            path: RepoPath::new(&format!("dir{}/sub{}/file{i}.bin", i % 3, i % 2)).unwrap(),
            blob: id,
            mode: FileMode::Regular,
        });
    }
    let revision = backing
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
    let counted = Arc::new(Counting::new(backing));
    let server = Node::start(Role::Server, Arc::clone(&counted));
    let cache_handler = Arc::new(ReadHandler::new(CachingReader::new(
        upstream(Role::Cache, server.addr).unwrap(),
        MemoryStore::new(32 << 20, Duration::from_secs(60)),
    )));
    let cache = Node::start(Role::Cache, Arc::clone(&cache_handler));
    Tiers {
        server,
        counted,
        cache,
        cache_handler,
        revision,
        blobs,
    }
}

type DaemonReader = Recording<CachingReader<Arc<ClientUpstream>, DiskStore>>;

fn daemon_reader(t: &Tiers, dir: &std::path::Path) -> Arc<DaemonReader> {
    Arc::new(Recording::new(
        CachingReader::new(
            upstream(Role::Daemon, t.cache.addr).unwrap(),
            DiskStore::open(dir, 64 << 20, 1 << 20, Duration::from_secs(60)).unwrap(),
        ),
        8,
    ))
}

fn never() -> AtomicBool {
    AtomicBool::new(false)
}

fn wait_until(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(20);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn warming_fetches_every_tree_and_blob_so_jobs_then_cost_the_tiers_above_nothing() {
    let t = tiers(30);
    let dir = tempfile::tempdir().unwrap();
    let reader = daemon_reader(&t, dir.path());

    let report = warm(&*reader, &[(repo(), t.revision)], u64::MAX, &never());
    assert_eq!(report.roots, 1);
    assert_eq!(report.blobs, 30);
    assert_eq!(report.trees, 1 + 3 + 6, "the root, three dirs, six subdirs");
    assert!(!report.interrupted);

    // A job now reads the whole revision and nothing goes above the daemon.
    let (server_before, cache_before) = (
        t.counted.object_requests(),
        t.cache_handler.reader().counters.hits()
            + t.cache_handler.reader().counters.upstream_requests(),
    );
    let again = warm(&*reader, &[(repo(), t.revision)], u64::MAX, &never());
    assert_eq!((again.trees, again.blobs), (report.trees, report.blobs));
    assert_eq!(t.counted.object_requests(), server_before);
    assert_eq!(
        t.cache_handler.reader().counters.hits()
            + t.cache_handler.reader().counters.upstream_requests(),
        cache_before,
        "the second pass was served from the daemon's disk"
    );
}

#[test]
fn the_blob_budget_limits_blobs_but_never_trees() {
    let t = tiers(30);
    let dir = tempfile::tempdir().unwrap();
    let reader = daemon_reader(&t, dir.path());
    let report = warm(&*reader, &[(repo(), t.revision)], 10_000, &never());
    assert_eq!(report.trees, 10, "all the trees");
    assert!(report.blobs >= 3 && report.blobs < 10, "{report:?}");
    assert_eq!(report.blobs + report.over_budget, 30);
    assert!(report.blob_bytes >= 10_000 && report.blob_bytes < 10_000 + 3200);
    assert!(!report.interrupted);
}

#[test]
fn a_root_that_no_longer_exists_is_counted_and_the_rest_still_warmed() {
    let t = tiers(6);
    let dir = tempfile::tempdir().unwrap();
    let reader = daemon_reader(&t, dir.path());
    let gone = ChangesetId::from_bytes([0xee; 32]);
    let report = warm(
        &*reader,
        &[(repo(), gone), (repo(), t.revision)],
        u64::MAX,
        &never(),
    );
    assert_eq!((report.missing, report.roots, report.blobs), (1, 1, 6));
}

#[test]
fn an_outage_pauses_warming_and_it_carries_on_where_it_left_off() {
    let mut t = tiers(30);
    let dir = tempfile::tempdir().unwrap();
    let reader = daemon_reader(&t, dir.path());
    // Warm the trees and a few blobs, then the cache and server disappear.
    let partial = warm(&*reader, &[(repo(), t.revision)], 9_000, &never());
    assert!(!partial.interrupted);
    t.cache.stop();
    t.server.stop();
    let paused = warm(&*reader, &[(repo(), t.revision)], u64::MAX, &never());
    assert!(paused.interrupted, "{paused:?}");
    assert!(
        paused.blobs >= partial.blobs,
        "what was held was still counted"
    );
    // Not a panic, not a hang: and the daemon still answers from what it has.
    use graftwood_tier::ObjectReader;
    let held = t
        .blobs
        .iter()
        .filter(|id| matches!(reader.blob_frame(&repo(), id), Ok(Some(_))))
        .count();
    assert_eq!(
        held as u64, partial.blobs,
        "exactly what was fetched is still served"
    );
}

#[test]
fn a_stop_request_ends_warming_promptly() {
    let t = tiers(30);
    t.counted.set_delay(Duration::from_millis(50));
    let dir = tempfile::tempdir().unwrap();
    let reader = daemon_reader(&t, dir.path());
    let stop = Arc::new(AtomicBool::new(false));
    let handle = {
        let (reader, stop, revision) = (Arc::clone(&reader), Arc::clone(&stop), t.revision);
        std::thread::spawn(move || warm(&*reader, &[(repo(), revision)], u64::MAX, &stop))
    };
    std::thread::sleep(Duration::from_millis(200));
    stop.store(true, Ordering::SeqCst);
    let started = Instant::now();
    let report = handle.join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(2));
    assert!(report.interrupted && report.blobs < 30, "{report:?}");
}

#[test]
fn what_jobs_read_becomes_the_snapshot_and_a_fresh_node_warms_from_it() {
    let t = tiers(12);
    let first = tempfile::tempdir().unwrap();
    let snapshot_path = first.path().join("snapshot");

    // Node one: a job reads the revision, and the warmer records and writes it.
    let reader = daemon_reader(&t, &first.path().join("objects"));
    let mut warmer = Warmer::start(
        Arc::clone(&reader),
        WarmConfig {
            snapshot: snapshot_path.clone(),
            refresh: Duration::from_millis(50),
            blob_budget: u64::MAX,
        },
    );
    {
        use graftwood_tier::ObjectReader;
        reader.root_tree(&repo(), &t.revision).unwrap().unwrap();
    }
    wait_until("the snapshot to be written", || snapshot_path.exists());
    warmer.stop();
    let (snapshot, skipped) = Snapshot::read(&snapshot_path).unwrap();
    assert_eq!(skipped, 0);
    assert_eq!(snapshot.roots, vec![(repo(), t.revision)]);

    // Node two has an empty disk and is given the snapshot ahead of time.
    let second = tempfile::tempdir().unwrap();
    let carried = second.path().join("carried-snapshot");
    std::fs::copy(&snapshot_path, &carried).unwrap();
    let reader2 = daemon_reader(&t, &second.path().join("objects"));
    let warmer2 = Warmer::start(
        Arc::clone(&reader2),
        WarmConfig {
            snapshot: carried,
            refresh: Duration::from_secs(3600),
            blob_budget: u64::MAX,
        },
    );
    wait_until("the new node to warm", || {
        warmer2.stats.blobs.load(Ordering::Relaxed) == 12
    });
    // Its first job finds everything on its own disk.
    let before = t.cache_handler.reader().counters.hits()
        + t.cache_handler.reader().counters.upstream_requests();
    let report = warm(&*reader2, &[(repo(), t.revision)], u64::MAX, &never());
    assert_eq!(report.blobs, 12);
    assert_eq!(
        t.cache_handler.reader().counters.hits()
            + t.cache_handler.reader().counters.upstream_requests(),
        before
    );
}

#[test]
fn a_warmer_with_the_tier_above_down_starts_stops_and_retries_later() {
    let mut t = tiers(6);
    let dir = tempfile::tempdir().unwrap();
    let snapshot = dir.path().join("snapshot");
    Snapshot {
        roots: vec![(repo(), t.revision)],
    }
    .write(&snapshot)
    .unwrap();
    t.cache.stop();
    t.server.stop();
    let reader = daemon_reader(&t, &dir.path().join("objects"));
    let mut warmer = Warmer::start(
        Arc::clone(&reader),
        WarmConfig {
            snapshot,
            refresh: Duration::from_secs(3600),
            blob_budget: u64::MAX,
        },
    );
    wait_until("a paused round", || {
        warmer.stats.interrupted_rounds.load(Ordering::Relaxed) >= 1
    });
    let started = Instant::now();
    warmer.stop();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "stopping did not wait out the refresh interval"
    );
}

#[test]
fn a_damaged_snapshot_does_not_stop_the_daemon() {
    let t = tiers(3);
    let dir = tempfile::tempdir().unwrap();
    let snapshot = dir.path().join("snapshot");
    std::fs::write(&snapshot, b"\xff\xfe not a snapshot at all \x00").unwrap();
    let reader = daemon_reader(&t, &dir.path().join("objects"));
    let mut warmer = Warmer::start(
        reader,
        WarmConfig {
            snapshot,
            refresh: Duration::from_secs(3600),
            blob_budget: u64::MAX,
        },
    );
    wait_until("a round", || {
        warmer.stats.rounds.load(Ordering::Relaxed) >= 1
    });
    warmer.stop();
}
