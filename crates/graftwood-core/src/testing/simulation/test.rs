//! Tests for the simulation itself: that its generator and schedule are reproducible,
//! that a clean run keeps every invariant, and that each way of breaking one is caught
//! with the seed in the message.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;

use graftwood_proto::{ObjectId, RefValue};

use super::{Config, Invariant, Rng, WriterKind, WriterSpec, run, run_on};
use crate::store::{LogRecord, MemoryMetadataStore, MemoryObjectStore, MetadataStore, Replayed};
use crate::testing::FaultMode;
use crate::{Error, Result};

fn racing() -> Config {
    Config::new(
        vec![
            WriterSpec::new(WriterKind::Updater, "main"),
            WriterSpec::new(WriterKind::Updater, "main"),
            WriterSpec::new(WriterKind::Lander, "main"),
            WriterSpec::new(WriterKind::Rebaser, "main"),
        ],
        120,
    )
}

#[test]
fn the_generator_gives_the_same_sequence_for_a_seed_and_a_different_one_for_another() {
    let take = |seed| {
        let mut rng = Rng::new(seed);
        (0..4).map(|_| rng.next_u64()).collect::<Vec<_>>()
    };
    assert_eq!(take(1), take(1));
    assert_ne!(take(1), take(2));
    // Pinned: if these change, every seed that ever failed stops reproducing.
    assert_eq!(
        take(1)[..3],
        [
            0x910a_2dec_8902_5cc1,
            0xbeeb_8da1_658e_ec67,
            0xf893_a2ee_fb32_555e
        ]
    );
    assert_eq!(take(2)[..2], [0x9758_35de_1c97_56ce, 0xbfc8_4610_0bfc_1e42]);
    let mut rng = Rng::new(9);
    assert!((0..100).all(|_| rng.below(3) < 3));
}

#[test]
fn a_schedule_is_the_same_on_two_runs_and_differs_between_seeds() {
    let first = run(3, &racing()).unwrap();
    assert_eq!(first, run(3, &racing()).unwrap(), "one seed, one run");
    let others: Vec<_> = (4..10).map(|seed| run(seed, &racing()).unwrap()).collect();
    assert!(
        others.iter().any(|report| *report != first),
        "other seeds schedule differently"
    );
    assert!(
        first.moves > 0 && first.conflicts > 0,
        "the writers raced: {first:?}"
    );
}

#[test]
fn clean_runs_keep_every_invariant_across_many_seeds() {
    for seed in 0..40 {
        run(seed, &racing()).unwrap_or_else(|violation| panic!("{violation}"));
    }
}

#[test]
fn writers_on_different_refs_never_lose_to_each_other() {
    let config = Config::new(
        vec![
            WriterSpec::new(WriterKind::Updater, "main"),
            WriterSpec::new(WriterKind::Updater, "release/1"),
            WriterSpec::new(WriterKind::Rebaser, "release/2"),
        ],
        90,
    );
    for seed in 0..20 {
        let report = run(seed, &config).unwrap_or_else(|violation| panic!("{violation}"));
        assert_eq!(report.conflicts, 0, "seed {seed}");
        assert!(report.moves > 0);
    }
}

#[test]
fn a_failed_durable_operation_restarts_the_repository_and_keeps_the_invariants() {
    for mode in [FaultMode::BeforeWrite, FaultMode::AfterWrite] {
        for n in [1, 4, 9, 17, 30] {
            for seed in 0..6 {
                let report = run(seed, &racing().with_fault(n, mode))
                    .unwrap_or_else(|violation| panic!("{mode:?} at {n}: {violation}"));
                assert_eq!(report.restarts, 1, "{mode:?} at {n}, seed {seed}");
            }
        }
    }
}

/// A store whose `swap_ref` moves the ref but reports the version it had before.
#[derive(Debug)]
struct StuckVersion(MemoryMetadataStore);

impl MetadataStore for StuckVersion {
    fn replay(&self, each: &mut dyn FnMut(Replayed) -> Result<()>) -> Result<()> {
        self.0.replay(each)
    }

    fn append(&self, record: &LogRecord) -> Result<()> {
        self.0.append(record)
    }

    fn swap_ref(&self, name: &str, expected: Option<ObjectId>, new: ObjectId) -> Result<RefValue> {
        let moved = self.0.swap_ref(name, expected, new)?;
        Ok(RefValue::new(
            name,
            new,
            moved.version.saturating_sub(1).max(1),
        ))
    }
}

#[test]
fn a_store_that_moves_a_ref_without_raising_its_version_is_caught_with_its_seed() {
    let violation = run_on(
        11,
        &racing(),
        Arc::new(MemoryObjectStore::new()),
        Arc::new(StuckVersion(MemoryMetadataStore::new())),
    )
    .unwrap_err();
    assert_eq!(violation.invariant, Invariant::RefVersion);
    assert_eq!(violation.seed, 11);
    assert!(
        violation
            .to_string()
            .starts_with("seed 11: invariant RefVersion broken at step "),
        "{violation}"
    );
}

/// A store that forgets a ref's target changeset's tree, as a lost write would.
#[derive(Debug)]
struct Forgetful(MemoryObjectStore);

impl crate::store::ObjectStore for Forgetful {
    fn put_all(&self, objects: &[crate::store::NewObject<'_>]) -> Result<()> {
        // Blobs the writers upload are accepted and then dropped.
        let kept: Vec<_> = objects
            .iter()
            .filter(|object| {
                object.kind != graftwood_proto::ObjectKind::Blob
                    || object.payload.starts_with(b"root")
            })
            .copied()
            .collect();
        self.0.put_all(&kept)
    }

    fn get(&self, id: ObjectId) -> Result<Arc<[u8]>> {
        self.0.get(id)
    }

    fn contains(&self, id: ObjectId) -> Result<bool> {
        Ok(self.0.contains(id))
    }
}

#[test]
fn a_ref_whose_blobs_are_missing_is_caught_as_unreachable_or_refused_by_the_engine() {
    let outcome = run_on(
        5,
        &racing(),
        Arc::new(Forgetful(MemoryObjectStore::new())),
        Arc::new(MemoryMetadataStore::new()),
    );
    let violation = outcome.unwrap_err();
    assert!(
        matches!(
            violation.invariant,
            Invariant::Reachable | Invariant::Unexpected
        ),
        "{violation}"
    );
    assert_eq!(violation.seed, 5);
}

#[test]
fn a_violation_names_its_seed_step_and_invariant() {
    let violation = super::Violation {
        seed: 42,
        step: 7,
        invariant: Invariant::OneWinner,
        detail: "two winners".to_owned(),
    };
    assert_eq!(
        violation.to_string(),
        "seed 42: invariant OneWinner broken at step 7: two winners"
    );
    let _: &dyn std::error::Error = &violation;
    assert_eq!(
        Error::NotFound(ObjectId::from_bytes([0; 32])).code(),
        "NotFound"
    );
}

#[test]
fn the_model_refuses_two_winners_of_one_expected_and_a_version_that_skips() {
    use super::Report;
    use super::check::Model;
    use super::writer::Event;

    let repo = crate::Repository::new();
    let id = |n: u8| ObjectId::from_bytes([n; 32]);
    let moved = |expected: u8, new: u8, version: u64| Event::Moved {
        name: "main".to_owned(),
        expected: Some(id(expected)),
        new: id(new),
        version,
    };
    let mut model = Model::new(&repo, id(0));
    let mut report = Report::default();
    // A first move needs the ref to have held `expected`: a model that has never seen the
    // ref says it held nothing, so the claim is refused rather than trusted.
    let first = model.apply(&moved(1, 2, 1), 2, &mut report).unwrap_err();
    assert_eq!(first.0, Invariant::RefVersion);
    let skipped = model.apply(&moved(1, 2, 5), 2, &mut report).unwrap_err();
    assert_eq!(skipped.0, Invariant::RefVersion);
    let lone = model
        .apply(
            &Event::Lost {
                name: "main".to_owned(),
            },
            1,
            &mut report,
        )
        .unwrap_err();
    assert_eq!(lone.0, Invariant::Independent);
}

#[test]
fn the_model_catches_a_second_winner_from_the_same_expected_tip() {
    use super::Report;
    use super::check::Model;
    use super::writer::Event;
    use graftwood_proto::{Change, CreateChangeset, EntryKind, RepoPath, UpdateRef};

    let mut repo = crate::Repository::new();
    let blob = repo.put_blob(b"x").unwrap();
    let change = Change::Upsert {
        path: RepoPath::new("a").unwrap(),
        kind: EntryKind::File,
        blob,
    };
    let root = repo
        .create_changeset(CreateChangeset::new(vec![], vec![change], "t", "m"))
        .unwrap()
        .id;
    repo.update_ref("main", UpdateRef::new(None, root)).unwrap();
    let mut model = Model::new(&repo, root);
    let mut report = Report::default();
    let moved = |new: u8, version: u64| Event::Moved {
        name: "main".to_owned(),
        expected: Some(root),
        new: ObjectId::from_bytes([new; 32]),
        version,
    };
    model.apply(&moved(1, 2), 2, &mut report).unwrap();
    let second = model.apply(&moved(2, 3), 2, &mut report).unwrap_err();
    assert_eq!(second.0, Invariant::OneWinner);
}
