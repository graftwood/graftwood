//! The fuzzer's own tests: a short run of every target on every `cargo test`,
//! the saved inputs that once failed (or would be worth never failing), and
//! that fuzzing the handlers leaves a repository intact.

use graftwood_fuzz::{ALL, Rng, Target, corpus_dir, fuzz, mutate, run_caught, saved_inputs};

#[test]
fn every_target_survives_a_short_run() {
    for target in ALL {
        let found = fuzz(target, 1, 4_000, None);
        assert!(
            found.failures.is_empty(),
            "{} failed:\n{}",
            target.name(),
            found.describe()
        );
        assert_eq!(found.runs, 4_000);
        // The run reached past the decoder: a useful share of inputs were valid.
        assert!(
            found.accepted * 20 > found.runs,
            "{}: only {} of {} inputs were valid, so the mutations are not reaching the code behind the decoder",
            target.name(),
            found.accepted,
            found.runs
        );
    }
}

#[test]
fn a_seed_replays_exactly() {
    for target in [Target::Request, Target::Paths, Target::Changeset] {
        let (a, b) = (fuzz(target, 77, 2_000, None), fuzz(target, 77, 2_000, None));
        assert_eq!(
            (a.runs, a.accepted),
            (b.runs, b.accepted),
            "{}",
            target.name()
        );
    }
    let seeds = Target::Request.seeds();
    let one = mutate(&mut Rng::new(5), &seeds[3], &seeds);
    let two = mutate(&mut Rng::new(5), &seeds[3], &seeds);
    assert_eq!(one, two);
}

#[test]
fn the_seed_corpus_itself_passes_and_is_valid() {
    for target in ALL {
        for seed in target.seeds() {
            assert!(
                target.accepts(&seed),
                "{}: a seed is not valid",
                target.name()
            );
            run_caught(target, &seed).unwrap_or_else(|e| panic!("{}: {e}", target.name()));
        }
    }
}

#[test]
fn every_saved_input_passes() {
    let mut replayed = 0;
    for target in ALL {
        for (path, data) in saved_inputs(target) {
            run_caught(target, &data).unwrap_or_else(|e| {
                panic!("{} fails again on {}: {e}", target.name(), path.display())
            });
            replayed += 1;
        }
    }
    assert!(
        replayed >= 20,
        "the saved inputs went missing from {}",
        corpus_dir(Target::Request).display()
    );
}

#[test]
fn hammering_the_handlers_leaves_the_repository_intact() {
    use graftwood_core::RepoId;
    use graftwood_server::fsck::FsckOptions;
    for target in [Target::Handler, Target::Guarded] {
        let found = fuzz(target, 99, 20_000, None);
        assert!(found.failures.is_empty(), "{}", found.describe());
    }
    // Whatever was thrown at it, what is in the store is still whole.
    let server = graftwood_fuzz::handler_server();
    let report = server
        .check_integrity(
            &RepoId::new("project").unwrap(),
            &FsckOptions {
                verify_blobs: true,
                recompute: true,
                ..FsckOptions::default()
            },
        )
        .unwrap();
    assert!(report.is_clean(), "{:?}", report.problems);
}
