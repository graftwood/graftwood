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

/// A metadata store over memory whose `replay` fails from the `n`th call on, and whose
/// `append` fails when `no_appends` is set.
#[derive(Debug)]
struct Broken {
    inner: MemoryMetadataStore,
    replays: std::sync::atomic::AtomicUsize,
    fail_replay_from: usize,
    no_appends: bool,
}

impl Broken {
    fn new(fail_replay_from: usize, no_appends: bool) -> Self {
        Self {
            inner: MemoryMetadataStore::new(),
            replays: std::sync::atomic::AtomicUsize::new(0),
            fail_replay_from,
            no_appends,
        }
    }
}

impl MetadataStore for Broken {
    fn replay(&self, each: &mut dyn FnMut(Replayed) -> Result<()>) -> Result<()> {
        let n = self
            .replays
            .fetch_add(1, std::sync::atomic::Ordering::SeqCst)
            + 1;
        if n >= self.fail_replay_from {
            return Err(Error::CorruptStore {
                reason: "replay refused".to_owned(),
            });
        }
        self.inner.replay(each)
    }

    fn append(&self, record: &LogRecord) -> Result<()> {
        if self.no_appends {
            return Err(Error::Storage {
                operation: "append",
                message: "refused".to_owned(),
            });
        }
        self.inner.append(record)
    }

    fn swap_ref(&self, name: &str, expected: Option<ObjectId>, new: ObjectId) -> Result<RefValue> {
        self.inner.swap_ref(name, expected, new)
    }
}

fn run_with(metadata: Broken, config: &Config) -> super::Violation {
    run_on(
        2,
        config,
        Arc::new(MemoryObjectStore::new()),
        Arc::new(metadata),
    )
    .unwrap_err()
}

#[test]
fn a_store_that_cannot_open_cannot_be_seeded_or_reopened_is_reported_at_the_step_it_failed() {
    let config = racing();
    let at_setup = run_with(Broken::new(1, false), &config);
    assert_eq!(
        (at_setup.step, at_setup.invariant),
        (0, Invariant::Unexpected)
    );
    let no_seed = run_with(Broken::new(usize::MAX, true), &config);
    assert_eq!(
        (no_seed.step, no_seed.invariant),
        (0, Invariant::Unexpected)
    );
    // Setup replays once, the run opens once more.
    let at_open = run_with(Broken::new(2, false), &config);
    assert_eq!(
        (at_open.step, at_open.invariant),
        (0, Invariant::Unexpected)
    );
    // A restart after an injected failure replays a third time, and must find the log whole.
    let at_restart = run_with(
        Broken::new(3, false),
        &racing().with_fault(5, FaultMode::BeforeWrite),
    );
    assert_eq!(at_restart.invariant, Invariant::LogOrder, "{at_restart}");
    assert!(at_restart.step > 0);
}

fn id(n: u8) -> ObjectId {
    ObjectId::from_bytes([n; 32])
}

/// A repository with a root, `main` at a second changeset, and a model of it.
fn small() -> (crate::Repository, super::check::Model, ObjectId) {
    use graftwood_proto::{Change, CreateChangeset, EntryKind, RepoPath, UpdateRef};
    let mut repo = crate::Repository::new();
    let blob = repo.put_blob(b"x").unwrap();
    let change = Change::Upsert {
        path: RepoPath::new("a").unwrap(),
        kind: EntryKind::File,
        blob,
    };
    let root = repo
        .create_changeset(CreateChangeset::new(vec![], vec![change], "t", "root"))
        .unwrap()
        .id;
    repo.update_ref("main", UpdateRef::new(None, root)).unwrap();
    let model = super::check::Model::new(&repo, root);
    (repo, model, root)
}

#[test]
fn a_landing_must_raise_the_version_exactly_when_it_moved_the_ref() {
    use super::Report;
    use super::writer::Event;
    let (_, mut model, _) = small();
    let landed = |version, moved| Event::Landed {
        name: "main".to_owned(),
        landed: id(9),
        version,
        moved,
    };
    let mut report = Report::default();
    model.apply(&landed(1, false), 2, &mut report).unwrap();
    assert_eq!(report.moves, 0);
    model.apply(&landed(2, true), 2, &mut report).unwrap();
    assert_eq!(report.moves, 1);
    assert_eq!(model.refs["main"], (id(9), 2));
    let wrong = model.apply(&landed(9, true), 2, &mut report).unwrap_err();
    assert_eq!(wrong.0, Invariant::RefVersion);
    let stuck = model.apply(&landed(3, false), 2, &mut report).unwrap_err();
    assert_eq!(stuck.0, Invariant::RefVersion);
}

#[test]
fn a_landing_found_in_the_log_must_have_moved_the_ref_by_one() {
    use graftwood_proto::UpdateRef;
    let (mut repo, mut model, root) = small();
    model.settle_landing(&repo, "main", 0).unwrap();
    let unchanged = model.settle_landing(&repo, "main", 1).unwrap_err();
    assert_eq!(
        unchanged.0,
        Invariant::RefVersion,
        "found, but the ref did not move"
    );
    // Move the ref once, as the landing would have: now the model follows it.
    let blob = repo.put_blob(b"y").unwrap();
    let next = repo
        .create_changeset(graftwood_proto::CreateChangeset::new(
            vec![root],
            vec![graftwood_proto::Change::Upsert {
                path: graftwood_proto::RepoPath::new("b").unwrap(),
                kind: graftwood_proto::EntryKind::File,
                blob,
            }],
            "t",
            "next",
        ))
        .unwrap()
        .id;
    repo.update_ref("main", UpdateRef::new(Some(root), next))
        .unwrap();
    model.settle_landing(&repo, "main", 1).unwrap();
    assert_eq!(model.refs["main"].1, 2);
    let missing = model.settle_landing(&repo, "gone", 1).unwrap_err();
    assert_eq!(missing.0, Invariant::Unexpected);
}

#[test]
fn the_check_notices_a_ref_the_writers_were_not_told_about_and_a_log_that_jumped() {
    let (mut repo, mut model, root) = small();
    model.check(&repo).unwrap();
    model.refs.insert("phantom".to_owned(), (id(1), 1));
    assert_eq!(model.check(&repo).unwrap_err().0, Invariant::RefVersion);
    model.refs.remove("phantom");
    model.log_len = 10;
    assert_eq!(
        model.check(&repo).unwrap_err().0,
        Invariant::LogOrder,
        "the log shrank"
    );
    model.log_len = repo.log_len();
    model.check(&repo).unwrap();
    // A step makes at most two changesets, so three more at once is a jump.
    for n in 0..3_u8 {
        let blob = repo.put_blob(&[n, 9]).unwrap();
        repo.create_changeset(graftwood_proto::CreateChangeset::new(
            vec![root],
            vec![graftwood_proto::Change::Upsert {
                path: graftwood_proto::RepoPath::new(format!("j{n}")).unwrap(),
                kind: graftwood_proto::EntryKind::File,
                blob,
            }],
            "t",
            "extra",
        ))
        .unwrap();
    }
    assert_eq!(
        model.check(&repo).unwrap_err().0,
        Invariant::LogOrder,
        "it grew by more than a step"
    );
}

/// An object store that stops admitting it holds anything once `forget` is set.
#[derive(Debug, Default)]
struct Amnesiac {
    inner: MemoryObjectStore,
    forget: std::sync::atomic::AtomicBool,
}

impl crate::store::ObjectStore for Amnesiac {
    fn put_all(&self, objects: &[crate::store::NewObject<'_>]) -> Result<()> {
        self.inner.put_all(objects)
    }

    fn get(&self, id: ObjectId) -> Result<Arc<[u8]>> {
        self.inner.get(id)
    }

    fn contains(&self, id: ObjectId) -> Result<bool> {
        Ok(!self.forget.load(std::sync::atomic::Ordering::SeqCst) && self.inner.contains(id))
    }
}

#[test]
fn a_blob_the_store_no_longer_holds_is_unreachable() {
    use graftwood_proto::{Change, CreateChangeset, EntryKind, RepoPath, UpdateRef};
    let objects = Arc::new(Amnesiac::default());
    let mut repo = crate::Repository::open(
        Box::new(Arc::clone(&objects)),
        Box::new(MemoryMetadataStore::new()),
        crate::FixedClock(1),
    )
    .unwrap();
    let blob = repo.put_blob(b"x").unwrap();
    let change = Change::Upsert {
        path: RepoPath::new("a").unwrap(),
        kind: EntryKind::File,
        blob,
    };
    let root = repo
        .create_changeset(CreateChangeset::new(vec![], vec![change], "t", "root"))
        .unwrap()
        .id;
    repo.update_ref("main", UpdateRef::new(None, root)).unwrap();
    let mut model = super::check::Model::new(&repo, root);
    model.check(&repo).unwrap();
    // A fresh model has verified nothing, so it looks again, and the blob is gone.
    objects
        .forget
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut fresh = super::check::Model::new(&repo, root);
    assert_eq!(fresh.check(&repo).unwrap_err().0, Invariant::Reachable);
}

#[test]
fn a_changeset_found_twice_in_a_refs_history_is_a_double_landing() {
    use super::writer::Writer;
    use graftwood_proto::{Change, CreateChangeset, EntryKind, RepoPath, UpdateRef};
    let mut repo = crate::Repository::new();
    let mut tip = None;
    for n in 0..3_u8 {
        let blob = repo.put_blob(&[n]).unwrap();
        let change = Change::Upsert {
            path: RepoPath::new(format!("f{n}")).unwrap(),
            kind: EntryKind::File,
            blob,
        };
        // Two changesets carry the tag `w0-1`: the same work landed twice.
        let message = if n == 0 {
            "root".to_owned()
        } else {
            "w0-1".to_owned()
        };
        let info = repo
            .create_changeset(CreateChangeset::new(
                tip.into_iter().collect(),
                vec![change],
                "t",
                message,
            ))
            .unwrap();
        tip = Some(info.id);
    }
    repo.update_ref("main", UpdateRef::new(None, tip.unwrap()))
        .unwrap();
    let mut writer = Writer::new(WriterSpec::new(WriterKind::Lander, "main"), 0);
    writer.made = 1;
    let found = super::each_landed_once(&repo, &[writer]).unwrap_err();
    assert_eq!(found.0, Invariant::LandedOnce);
    assert!(found.1.contains("w0-1"));
    let none = Writer::new(WriterSpec::new(WriterKind::Lander, "main"), 0);
    super::each_landed_once(&repo, &[none]).unwrap();
}

#[test]
fn editors_of_one_file_land_in_any_order_without_losing_an_edit() {
    let config = Config::new(
        vec![
            WriterSpec::new(WriterKind::Editor, "main"),
            WriterSpec::new(WriterKind::Editor, "main"),
            WriterSpec::new(WriterKind::Editor, "main"),
            WriterSpec::new(WriterKind::Lander, "main"),
        ],
        200,
    );
    for seed in 0..40 {
        let report = run(seed, &config).unwrap();
        assert!(report.moves > 0, "seed {seed}");
    }
}

#[test]
fn editors_keep_their_edits_through_an_injected_storage_failure() {
    let editors = Config::new(
        vec![
            WriterSpec::new(WriterKind::Editor, "main"),
            WriterSpec::new(WriterKind::Editor, "main"),
        ],
        120,
    );
    for n in (1..60).step_by(7) {
        for mode in [FaultMode::BeforeWrite, FaultMode::AfterWrite] {
            for seed in 0..4 {
                run(seed, &editors.clone().with_fault(n, mode)).unwrap();
            }
        }
    }
}

#[test]
fn a_lost_edit_and_a_missing_ref_are_reported_as_the_edits_kept_invariant() {
    use super::writer::{SHARED, Writer};
    use super::{edits_kept, seed_repository};
    use graftwood_proto::{Change, CreateChangeset, EntryKind, RepoPath, UpdateRef};

    let config = Config::new(vec![WriterSpec::new(WriterKind::Editor, "main")], 1);
    let mut repo = crate::Repository::with_clock(crate::FixedClock(1));
    let root = seed_repository(&mut repo, &config).unwrap();
    let writers = vec![Writer::new(config.writers[0].clone(), 0)];
    assert_eq!(
        edits_kept(&repo, &writers),
        Ok(()),
        "nothing landed, nothing owed"
    );

    // Line 0 is overwritten by something that is not the editor's.
    let seeded = String::from_utf8(
        repo.read_file(root, &RepoPath::new(SHARED).unwrap())
            .unwrap()
            .to_vec(),
    )
    .unwrap();
    let stolen = seeded.replacen("line 0", "stolen", 1);
    let blob = repo.put_blob(stolen.as_bytes()).unwrap();
    let tip = repo
        .create_changeset(CreateChangeset::new(
            vec![root],
            vec![Change::Upsert {
                path: RepoPath::new(SHARED).unwrap(),
                kind: EntryKind::File,
                blob,
            }],
            "other",
            "not an editor's",
        ))
        .unwrap()
        .id;
    repo.update_ref("main", UpdateRef::new(Some(root), tip))
        .unwrap();
    let (invariant, detail) = edits_kept(&repo, &writers).unwrap_err();
    assert_eq!(invariant, Invariant::EditsKept);
    assert!(
        detail.contains("\"stolen\"") && detail.contains("\"line 0\""),
        "{detail}"
    );

    let missing = vec![Writer::new(WriterSpec::new(WriterKind::Editor, "nope"), 0)];
    assert_eq!(
        edits_kept(&repo, &missing).unwrap_err().0,
        Invariant::EditsKept
    );
}
