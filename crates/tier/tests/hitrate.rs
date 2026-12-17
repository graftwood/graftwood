//! Hit rates are measured per tier, and a realistic load keeps each above
//! 99% (task 6.7, ADR 0045).

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::*;
use graftwood_client::Client;
use graftwood_core::{BlobId, Change, ChangesetId, FileMode, RepoId, RepoPath, TreeId};
use graftwood_proto::{NewChangeset, ObjectService};
use graftwood_server::InMemoryServer;
use graftwood_tier::disk::DiskStore;
use graftwood_tier::metrics::{Metered, Prom};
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

fn revision(backing: &InMemoryServer, files: usize) -> Revision {
    let mut changes = Vec::new();
    let mut blobs = Vec::new();
    for i in 0..files {
        let id = backing
            .upload_blob(&repo(), format!("file {i}").into_bytes())
            .unwrap();
        blobs.push(id);
        changes.push(Change::Upsert {
            path: RepoPath::new(&format!("d{}/f{i}.txt", i % 5)).unwrap(),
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
    let top = backing.get_tree(&repo(), &root).unwrap().unwrap();
    for (_, entry) in top.iter() {
        if let graftwood_core::TreeEntry::Dir(id) = entry {
            trees.push(*id);
        }
    }
    Revision {
        changeset,
        trees,
        blobs,
    }
}

/// What one job does: read a revision, every tree and every file.
fn job(client: &mut Client, r: &Revision) {
    client
        .get_changeset(&repo(), &r.changeset)
        .unwrap()
        .unwrap();
    client
        .get_root_tree(&repo(), &r.changeset)
        .unwrap()
        .unwrap();
    for t in &r.trees {
        client.get_tree(&repo(), t).unwrap().unwrap();
    }
    for b in &r.blobs {
        client.get_blob(&repo(), b).unwrap().unwrap();
    }
}

fn rendered<M: Metered>(tier: &'static str, m: &M) -> String {
    let mut p = Prom::new(tier);
    m.report(&mut p);
    p.finish()
}

fn rate_in(text: &str, tier: &str) -> f64 {
    let prefix = format!("graftwood_hit_rate{{tier=\"{tier}\"}} ");
    text.lines()
        .find_map(|l| l.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("no hit rate in\n{text}"))
        .parse()
        .unwrap()
}

#[test]
fn a_fleet_of_jobs_keeps_the_daemon_and_cache_above_99_percent_and_the_server_nearly_idle() {
    let backing = InMemoryServer::in_memory();
    let rev = revision(&backing, 40);
    let counted = Arc::new(Counting::new(backing));
    let server = Node::start(Role::Server, Arc::clone(&counted));
    let cache_handler = Arc::new(ReadHandler::new(CachingReader::new(
        upstream(Role::Cache, server.addr).unwrap(),
        MemoryStore::new(32 << 20, Duration::from_secs(60)),
    )));
    let cache = Node::start(Role::Cache, Arc::clone(&cache_handler));

    // One daemon serving this node's 300 jobs.
    let dir = tempfile::tempdir().unwrap();
    let daemon_handler: Arc<ReadHandler<CachingReader<Arc<ClientUpstream>, DiskStore>>> =
        Arc::new(ReadHandler::new(CachingReader::new(
            upstream(Role::Daemon, cache.addr).unwrap(),
            DiskStore::open(dir.path(), 64 << 20, 1 << 20, Duration::from_secs(60)).unwrap(),
        )));
    let daemon = Node::start(Role::Daemon, Arc::clone(&daemon_handler));
    let mut jobs = daemon.client();
    for _ in 0..300 {
        job(&mut jobs, &rev);
    }
    // And 150 other nodes whose daemons ask the same cache (each node's first
    // job misses its own daemon, so the cache sees one job's worth from each).
    let mut other_nodes = cache.client();
    for _ in 0..150 {
        job(&mut other_nodes, &rev);
    }

    let daemon_text = rendered("daemon", &daemon_handler);
    let cache_text = rendered("cache", &cache_handler);
    let (d, c) = (
        rate_in(&daemon_text, "daemon"),
        rate_in(&cache_text, "cache"),
    );
    eprintln!("daemon hit rate {d:.4}, cache hit rate {c:.4}");
    assert!(d > 0.99, "daemon {d}\n{daemon_text}");
    assert!(c > 0.99, "cache {c}\n{cache_text}");

    let objects = 1 + 1 + rev.trees.len() + rev.blobs.len();
    assert_eq!(
        counted.object_requests() as usize,
        objects,
        "the server answered each object once for 450 jobs"
    );
    assert!(cache_text.contains("graftwood_store_memory_bytes{tier=\"cache\"}"));
    assert!(daemon_text.contains("graftwood_store_disk_bytes{tier=\"daemon\"}"));
}

#[test]
fn a_cold_tier_shows_a_low_rate_that_recovers() {
    let backing = InMemoryServer::in_memory();
    let rev = revision(&backing, 20);
    let server = Node::start(Role::Server, Arc::new(backing));
    let handler = Arc::new(ReadHandler::new(CachingReader::new(
        upstream(Role::Cache, server.addr).unwrap(),
        MemoryStore::new(32 << 20, Duration::from_secs(60)),
    )));
    let cache = Node::start(Role::Cache, Arc::clone(&handler));
    let mut c = cache.client();
    assert_eq!(
        rate_in(&rendered("cache", &handler), "cache"),
        1.0,
        "nothing asked yet"
    );
    job(&mut c, &rev);
    let cold = rate_in(&rendered("cache", &handler), "cache");
    assert_eq!(cold, 0.0, "the first job missed everything");
    for _ in 0..99 {
        job(&mut c, &rev);
    }
    let warm = rate_in(&rendered("cache", &handler), "cache");
    assert!(warm > 0.98, "{warm}");
}
