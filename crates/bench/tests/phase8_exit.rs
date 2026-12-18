//! The Phase 8 exit test: a fleet under continuous load stays whole and does
//! not degrade (the soak), and a backup taken while it is under load restores
//! to a repository that passes the integrity check with every blob read.
//!
//! The simulation (ADR 0058) and fault-injection suites are the other two
//! exit criteria: `crates/server/src/simulation.rs` and
//! `crates/tier/tests/simulation.rs`.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use graftwood_bench::{Fleet, repo, soak};
use graftwood_core::{RefName, RepoPath};
use graftwood_server::Server;
use graftwood_server::backup::{backup, restore};
use graftwood_server::fsck::FsckOptions;
use graftwood_store::{FsBlobStore, SqliteStore};

#[test]
fn a_soaked_fleet_is_whole_and_a_backup_taken_under_load_restores() {
    let fleet = Fleet::start_with(2);
    let populated = fleet.populate(150, 15, 800);

    // The soak, with a backup of the live data taken half way through.
    let dest = fleet.scratch().join("backup-under-load");
    let taken = Arc::new(Mutex::new(None));
    let report = {
        let (db, blobs, dest, taken) = (
            fleet.database_path(),
            fleet.blobs_path(),
            dest.clone(),
            Arc::clone(&taken),
        );
        soak(&fleet, Duration::from_secs(12), 3, 3, move || {
            *taken.lock().unwrap() = Some(backup(&db, Some(&blobs), &dest));
        })
    };
    eprintln!("soak: {:?}", report.json());
    let problems = report.problems();
    assert!(
        problems.is_empty(),
        "the soak found: {problems:?}\n{report:?}"
    );
    assert!(report.landed > 20 && report.checkouts > 3, "{report:?}");

    // The live repository is whole, every blob read and every root tree rebuilt.
    let live = fleet
        .server_handle()
        .check_integrity(
            &repo(),
            &FsckOptions {
                verify_blobs: true,
                recompute: true,
                ..FsckOptions::default()
            },
        )
        .unwrap();
    assert!(live.is_clean(), "{:?}", live.problems);
    assert!(live.changesets > 20);

    // The backup taken under load worked...
    let made = taken.lock().unwrap().take().expect("the backup ran");
    let made = made.unwrap_or_else(|e| panic!("the backup failed: {e}"));
    assert!(made.blobs_copied > 0 && !made.metadata_only);

    // ...restores into a place with nothing in it...
    let place = tempfile::tempdir().unwrap();
    let (db, blobs) = (place.path().join("meta.db"), place.path().join("blobs"));
    let restored = restore(&dest, &db, Some(&blobs), false).unwrap();
    assert_eq!(restored.repos, vec![repo()]);

    // ...to a repository that passes the same checks...
    let server = Server::new(
        FsBlobStore::open(&blobs).unwrap(),
        SqliteStore::open(&db).unwrap(),
    );
    let report = server
        .check_integrity(
            &repo(),
            &FsckOptions {
                verify_blobs: true,
                recompute: true,
                ..FsckOptions::default()
            },
        )
        .unwrap();
    assert!(report.is_clean(), "{:?}", report.problems);
    assert!(report.changesets >= 1 && report.changesets <= live.changesets);

    // ...that is an earlier state of the live one: its main is in the live
    // history, and the files populated before the soak are all readable.
    let main = RefName::new("main").unwrap();
    let restored_tip = server.get_ref(&repo(), &main).unwrap().unwrap();
    let live_tip = fleet
        .server_handle()
        .get_ref(&repo(), &main)
        .unwrap()
        .unwrap();
    assert!(
        fleet
            .server_handle()
            .is_ancestor(&repo(), &restored_tip, &live_tip)
            .unwrap(),
        "the backup is an earlier state of the repository it came from"
    );
    assert!(
        server
            .is_ancestor(&repo(), &populated, &restored_tip)
            .unwrap()
    );
    let file = server
        .file_at(
            &repo(),
            &restored_tip,
            &RepoPath::new("d0/s0/f0.txt").unwrap(),
        )
        .unwrap();
    assert!(file.is_some(), "the files that were there before are there");
}
