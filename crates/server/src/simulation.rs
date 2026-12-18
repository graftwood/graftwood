//! Hermetic simulation of the server on a failing store (task 8.7, ADR 0058).
//!
//! A seeded generator drives the real write path (create, land, rebase) while
//! the metadata store is made to fail: before a write, after one has
//! committed (a lost acknowledgement), on trees, and on ref swaps, and swaps
//! are lost to a rival. Callers retry as real ones do. A model kept from what
//! was asked, never from what was answered, is checked against the result:
//!
//! - every operation eventually succeeds, because retries are safe;
//! - `main` ends at a tip holding exactly the model's files;
//! - the ref log is an unbroken chain and `main` only moved forward;
//! - the integrity checker finds nothing wrong, including a full rebuild of
//!   every root tree.
//!
//! The fleet half of this simulation, with the cache and daemon, is
//! `crates/tier/tests/simulation.rs`. `GW_SIM_SEED=n` runs one seed.

use std::collections::BTreeMap;
use std::sync::atomic::Ordering;

use graftwood_core::{BlobId, Change, ChangesetId, FileMode, RefName, RepoId, RepoPath};
use graftwood_proto::LandOutcome;

use crate::NewChangeset;
use crate::fsck::FsckOptions;
use crate::testutil::{FaultyServer, faulty_server};

fn repo() -> RepoId {
    RepoId::new("sim").unwrap()
}

fn main_ref() -> RefName {
    RefName::new("main").unwrap()
}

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
}

const POOL: [&str; 8] = [
    "a.txt",
    "b.txt",
    "src/x.rs",
    "src/y.rs",
    "src/deep/z.rs",
    "docs/readme.md",
    "docs/guide/h.md",
    "c/d/e/f.txt",
];

type Files = BTreeMap<&'static str, Vec<u8>>;

struct Tip {
    id: ChangesetId,
    files: Files,
}

/// Arm some faults on the store, as a bad hour would.
fn arm(server: &FaultyServer, rng: &mut Rng) {
    let meta = server.meta();
    let n = 1 + rng.below(3);
    for _ in 0..n {
        let count = 1 + rng.below(3);
        match rng.below(6) {
            0 => meta.fail_append_before.fetch_add(count, Ordering::SeqCst),
            1 => meta.fail_append_after.fetch_add(count, Ordering::SeqCst),
            2 => meta.fail_put_tree.fetch_add(count, Ordering::SeqCst),
            3 => meta.fail_swap_before.fetch_add(count, Ordering::SeqCst),
            4 => meta.fail_swap_after.fetch_add(count, Ordering::SeqCst),
            _ => meta.lose_swaps.fetch_add(count, Ordering::SeqCst),
        };
    }
}

fn disarm(server: &FaultyServer) {
    let meta = server.meta();
    for counter in [
        &meta.fail_append_before,
        &meta.fail_append_after,
        &meta.fail_put_tree,
        &meta.fail_swap_before,
        &meta.fail_swap_after,
        &meta.lose_swaps,
    ] {
        counter.store(0, Ordering::SeqCst);
    }
}

/// Run one seed and return how many faults were actually met on the way (so
/// the test can be sure it exercised some).
fn run(seed: u64, steps: usize) -> Result<usize, String> {
    let server = faulty_server();
    let mut rng = Rng::new(seed);
    let mut tips: Vec<Tip> = Vec::new();
    let mut counter = 0u64;
    let mut faults_met = 0usize;

    for step in 0..steps {
        // The base: the tip, or an older tip with only untouched paths to edit.
        let (base, allowed): (Option<usize>, Vec<&'static str>) = if tips.is_empty() {
            (None, POOL.to_vec())
        } else if tips.len() > 2 && rng.below(4) == 0 {
            let idx = rng.below(tips.len() - 1);
            let allowed: Vec<&'static str> = POOL
                .iter()
                .copied()
                .filter(|p| {
                    tips[idx..]
                        .windows(2)
                        .all(|w| w[0].files.get(*p) == w[1].files.get(*p))
                })
                .collect();
            if allowed.is_empty() {
                continue;
            }
            (Some(idx), allowed)
        } else {
            (Some(tips.len() - 1), POOL.to_vec())
        };
        let base_files = base.map(|i| tips[i].files.clone()).unwrap_or_default();

        let mut edits: Vec<(&'static str, Option<Vec<u8>>)> = Vec::new();
        for _ in 0..1 + rng.below(3) {
            let path = allowed[rng.below(allowed.len())];
            if edits.iter().any(|(p, _)| *p == path) {
                continue;
            }
            counter += 1;
            let content = format!("v{counter} of {}\n", rng.next() % 997).into_bytes();
            if base_files.contains_key(path) && rng.below(4) == 0 {
                edits.push((path, None));
            } else {
                edits.push((path, Some(content)));
            }
        }

        if rng.below(10) < 6 {
            arm(&server, &mut rng);
        }

        // Retry every step, as a client does, until it works.
        let blob_of = |bytes: &[u8]| BlobId::of(bytes);
        let request = |blobs: &BTreeMap<&'static str, BlobId>| NewChangeset {
            parents: base.map(|i| vec![tips[i].id]).unwrap_or_default(),
            changes: edits
                .iter()
                .map(|(path, content)| match content {
                    Some(_) => Change::Upsert {
                        path: RepoPath::new(path).unwrap(),
                        blob: blobs[path],
                        mode: FileMode::Regular,
                    },
                    None => Change::Delete {
                        path: RepoPath::new(path).unwrap(),
                    },
                })
                .collect(),
            author: "sim".into(),
            message: format!("step {step}"),
            timestamp_secs: 1_700_000_000 + step as i64,
        };
        let mut blobs: BTreeMap<&'static str, BlobId> = BTreeMap::new();
        let mut created: Option<ChangesetId> = None;
        let mut landed = false;
        for attempt in 0..60 {
            if attempt > 0 {
                faults_met += 1;
            }
            // Upload (idempotent), create (idempotent), land (idempotent).
            let mut failed = false;
            for (path, content) in &edits {
                if let Some(bytes) = content {
                    match server.upload_blob(&repo(), bytes.clone()) {
                        Ok(id) => {
                            blobs.insert(path, id);
                        }
                        Err(_) => failed = true,
                    }
                }
            }
            if failed {
                continue;
            }
            if created.is_none() {
                match server.create_changeset(&repo(), request(&blobs)) {
                    Ok(c) => created = Some(c.id),
                    Err(_) => continue,
                }
            }
            match server.land(&repo(), &created.expect("set above"), &main_ref()) {
                Ok(LandOutcome::Landed { .. } | LandOutcome::AlreadyLanded { .. }) => {
                    landed = true;
                    break;
                }
                Ok(LandOutcome::Contended { .. }) | Err(_) => continue,
                Ok(LandOutcome::Conflicts { conflicts, .. }) => {
                    return Err(format!(
                        "seed {seed} step {step}: disjoint work conflicted: {conflicts:?}"
                    ));
                }
            }
        }
        disarm(&server);
        if !landed {
            return Err(format!("seed {seed} step {step}: never landed in 60 tries"));
        }
        let _ = blob_of;

        // Model: the new tip is the old tip plus the edits.
        let mut expected: Files = tips.last().map(|t| t.files.clone()).unwrap_or_default();
        for (path, content) in &edits {
            match content {
                Some(bytes) => expected.insert(path, bytes.clone()),
                None => expected.remove(path),
            };
        }
        let head = server
            .get_ref(&repo(), &main_ref())
            .map_err(|e| format!("seed {seed} step {step}: {e}"))?
            .ok_or_else(|| format!("seed {seed} step {step}: main does not exist"))?;
        if let Some(previous) = tips.last()
            && !server
                .is_ancestor(&repo(), &previous.id, &head)
                .map_err(|e| e.to_string())?
        {
            return Err(format!(
                "seed {seed} step {step}: main did not move forward"
            ));
        }
        for path in POOL {
            let got = server
                .file_at(&repo(), &head, &RepoPath::new(path).unwrap())
                .map_err(|e| format!("seed {seed} step {step}: {e}"))?;
            let want = expected.get(path).map(|b| BlobId::of(b));
            if got.map(|f| f.blob) != want {
                return Err(format!(
                    "seed {seed} step {step}: {path} at the new tip is {:?}, the model says {:?}",
                    got.map(|f| f.blob),
                    want
                ));
            }
        }
        tips.push(Tip {
            id: head,
            files: expected,
        });
    }

    // The ref log is an unbroken chain of moves forward, with no repeats.
    let log = server
        .ref_updates(&repo(), 0, 100_000)
        .map_err(|e| format!("seed {seed}: {e}"))?;
    let mut previous: Option<ChangesetId> = None;
    for update in &log {
        if update.old != previous {
            return Err(format!(
                "seed {seed}: ref update {} has old {:?}, the chain expected {:?}",
                update.seq, update.old, previous
            ));
        }
        if update.new == previous {
            return Err(format!(
                "seed {seed}: ref update {} changed nothing",
                update.seq
            ));
        }
        previous = update.new;
    }
    if previous != tips.last().map(|t| t.id) {
        return Err(format!(
            "seed {seed}: the ref log ends somewhere main is not"
        ));
    }

    // Nothing was left damaged, even after all those failures.
    let report = server
        .check_integrity(
            &repo(),
            &FsckOptions {
                verify_blobs: true,
                recompute: true,
                ..FsckOptions::default()
            },
        )
        .map_err(|e| format!("seed {seed}: {e}"))?;
    if !report.is_clean() {
        return Err(format!("seed {seed}: fsck found {:?}", report.problems));
    }
    Ok(faults_met)
}

fn seeds() -> Vec<u64> {
    if let Ok(one) = std::env::var("GW_SIM_SEED") {
        return vec![one.parse().expect("GW_SIM_SEED is a number")];
    }
    let n: u64 = std::env::var("GW_SIM_SEEDS")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(40);
    (1..=n).collect()
}

#[test]
fn the_write_path_survives_store_failures_and_lost_races() {
    let mut failures = Vec::new();
    let mut met = 0;
    for seed in seeds() {
        match run(seed, 60) {
            Ok(n) => met += n,
            Err(e) => failures.push(e),
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
    assert!(
        met > 50,
        "only {met} faults were met: the simulation is not testing failures"
    );
}
