//! A deterministic simulation of concurrent writers against the engine.
//!
//! Several simulated writers share one repository, and a seeded scheduler picks which of
//! them takes the next engine call. A writer's read-modify-write sequence spans several
//! calls, so other writers' calls fall in between, which is where the interleavings that
//! break concurrency claims live. After every step the invariants of [`Invariant`] are
//! checked, and a broken one is returned as a [`Violation`] that carries the seed. The same
//! seed gives the same run on every machine: there are no threads, clocks, or network.
//!
//! [`run`] uses the engine's in-memory stores; [`run_on`] takes the stores, so a test can
//! hand it one that misbehaves and see the violation it must produce. A [`Config::fault`]
//! makes one durable operation fail, after which the repository is reopened from its
//! stores and each writer asks the repository what happened before it tries again.
//!
//! ```
//! use graftwood_core::testing::simulation::{Config, WriterKind, WriterSpec, run};
//!
//! let config = Config::new(
//!     vec![
//!         WriterSpec::new(WriterKind::Updater, "main"),
//!         WriterSpec::new(WriterKind::Lander, "main"),
//!         WriterSpec::new(WriterKind::Updater, "release/1"),
//!     ],
//!     60,
//! );
//! let report = run(7, &config)?;
//! assert!(report.moves > 0);
//! # Ok::<(), graftwood_core::testing::simulation::Violation>(())
//! ```

mod check;
mod types;
mod writer;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use graftwood_proto::{Change, CreateChangeset, EntryKind, ObjectId, RepoPath, UpdateRef};

use self::check::Model;
use self::writer::Writer;
use super::{Faults, FaultyMetadataStore, FaultyObjectStore};
use crate::store::{MemoryMetadataStore, MemoryObjectStore, MetadataStore, ObjectStore};
use crate::{Error, FixedClock, Repository};

pub use types::{Config, Invariant, Report, Rng, Violation, WriterKind, WriterSpec};

/// Runs `config` under `seed` against fresh in-memory stores.
///
/// # Errors
///
/// Returns the [`Violation`] of the first invariant a step broke.
pub fn run(seed: u64, config: &Config) -> Result<Report, Violation> {
    run_on(
        seed,
        config,
        Arc::new(MemoryObjectStore::new()),
        Arc::new(MemoryMetadataStore::new()),
    )
}

/// Runs `config` under `seed` against the given empty stores, which the harness wraps with
/// the fault plan of `config`.
///
/// # Errors
///
/// Returns the [`Violation`] of the first invariant a step broke.
pub fn run_on(
    seed: u64,
    config: &Config,
    objects: Arc<dyn ObjectStore>,
    metadata: Arc<dyn MetadataStore>,
) -> Result<Report, Violation> {
    let fail = |step: usize, invariant: Invariant, detail: String| Violation {
        seed,
        step,
        invariant,
        detail,
    };
    // Setup is not part of the run: a root changeset and each ref, written straight to the
    // stores, so a fault plan counts only what the writers do.
    let mut setup = Repository::open(
        Box::new(Arc::clone(&objects)),
        Box::new(Arc::clone(&metadata)),
        FixedClock(1),
    )
    .map_err(|error| fail(0, Invariant::Unexpected, error.to_string()))?;
    let root = seed_repository(&mut setup, config)
        .map_err(|error| fail(0, Invariant::Unexpected, error.to_string()))?;
    drop(setup);

    let faults = config
        .fault
        .map_or_else(Faults::never, |(n, mode)| Faults::at(n, mode));
    let objects = Arc::new(FaultyObjectStore::new(objects, faults.clone()));
    let metadata = Arc::new(FaultyMetadataStore::new(metadata, faults));
    let open = || {
        Repository::open(
            Box::new(Arc::clone(&objects)),
            Box::new(Arc::clone(&metadata)),
            FixedClock(1),
        )
    };
    let mut repo = open().map_err(|error| fail(0, Invariant::Unexpected, error.to_string()))?;
    let mut model = Model::new(&repo, root);
    let mut writers: Vec<Writer> = config
        .writers
        .iter()
        .cloned()
        .enumerate()
        .map(|(index, spec)| Writer::new(spec, index))
        .collect();
    let sharing: Vec<usize> = writers
        .iter()
        .map(|writer| {
            config
                .writers
                .iter()
                .filter(|other| other.ref_name == writer.ref_name())
                .count()
        })
        .collect();
    let mut rng = Rng::new(seed);
    let mut report = Report::default();
    for step in 1..=config.steps {
        let index = rng.below(writers.len());
        let writer = &mut writers[index];
        let was_landing = writer.is_landing();
        let mut restarted = false;
        let outcome = match writer.step(&mut repo) {
            Ok(event) => Ok(Some(event)),
            Err(Error::Storage { .. }) => {
                // The process died, or the answer was lost. Reopen from the stores, then
                // ask what the failed call did.
                repo =
                    open().map_err(|error| fail(step, Invariant::LogOrder, error.to_string()))?;
                report.restarts += 1;
                restarted = true;
                Ok(writer.recover(&repo))
            }
            Err(error) => Err(error),
        };
        let event =
            outcome.map_err(|error| fail(step, Invariant::Unexpected, error.to_string()))?;
        if let Some(event) = event {
            model
                .apply(&event, sharing[index], &mut report)
                .map_err(|(invariant, detail)| fail(step, invariant, detail))?;
        }
        if restarted && was_landing {
            // A failed landing: read from the log whether it took effect before it is
            // tried again, so it is never repeated blindly.
            report.landing_asks += 1;
            let tag = writers[index].tag();
            let name = writers[index].ref_name().to_owned();
            let count = check::landed_count(&repo, &name, &tag)
                .map_err(|error| fail(step, Invariant::Unexpected, error.to_string()))?;
            if count > 1 {
                return Err(fail(
                    step,
                    Invariant::LandedOnce,
                    format!("{tag} is on the ref's history {count} times"),
                ));
            }
            model
                .settle_landing(&repo, &name, count)
                .map_err(|(invariant, detail)| fail(step, invariant, detail))?;
            writers[index].settle_landing(count);
        }
        model
            .check(&repo)
            .map_err(|(invariant, detail)| fail(step, invariant, detail))?;
    }
    each_landed_once(&repo, &writers)
        .map_err(|(invariant, detail)| fail(config.steps, invariant, detail))?;
    edits_kept(&repo, &writers)
        .map_err(|(invariant, detail)| fail(config.steps, invariant, detail))?;
    report.changesets = repo.log_len();
    Ok(report)
}

/// Checks that no changeset a writer made is on its ref's history more than once.
fn each_landed_once(repo: &Repository, writers: &[Writer]) -> Result<(), (Invariant, String)> {
    for writer in writers {
        for tag in writer.tags() {
            let count = check::landed_count(repo, writer.ref_name(), &tag)
                .map_err(|error| (Invariant::Unexpected, error.to_string()))?;
            if count > 1 {
                return Err((
                    Invariant::LandedOnce,
                    format!("{tag} is on {}'s history {count} times", writer.ref_name()),
                ));
            }
        }
    }
    Ok(())
}

/// Checks that each editor's line of the shared file holds its last landed edit: merging by
/// line, whatever order the landings came in, loses none.
fn edits_kept(repo: &Repository, writers: &[Writer]) -> Result<(), (Invariant, String)> {
    let broken = |detail: String| (Invariant::EditsKept, detail);
    for writer in writers.iter().filter(|writer| writer.is_editor()) {
        let tip = repo
            .get_ref(writer.ref_name())
            .map_err(|error| broken(error.to_string()))?
            .target;
        let text = repo
            .read_file(
                tip,
                &RepoPath::new(writer::SHARED).map_err(|error| broken(error.to_string()))?,
            )
            .map_err(|error| broken(error.to_string()))?;
        let text = String::from_utf8_lossy(&text);
        let line = text.lines().nth(writer.edited_line()).unwrap_or_default();
        let mut last = None;
        for n in 1..=writer.made {
            let tag = format!("w{}-{n}", writer.index());
            let count = check::landed_count(repo, writer.ref_name(), &tag)
                .map_err(|error| broken(error.to_string()))?;
            if count == 1 {
                last = Some(n);
            }
        }
        let expected = last.map_or_else(
            || format!("line {}", writer.edited_line()),
            |n| writer.edit_text(n),
        );
        if line != expected {
            return Err(broken(format!(
                "line {} of the shared file is {line:?}, expected {expected:?}",
                writer.edited_line()
            )));
        }
    }
    Ok(())
}

/// Writes a root changeset and a ref at it for each distinct ref the writers use, and
/// returns the root.
fn seed_repository(repo: &mut Repository, config: &Config) -> crate::Result<ObjectId> {
    let blob = repo.put_blob(b"root")?;
    let mut changes = vec![Change::Upsert {
        path: RepoPath::new("root.txt")?,
        kind: EntryKind::File,
        blob,
    }];
    if config
        .writers
        .iter()
        .any(|spec| spec.kind == WriterKind::Editor)
    {
        let shared = (0..writer::SHARED_LINES).fold(String::new(), |mut out, n| {
            out.push_str("line ");
            out.push_str(&n.to_string());
            out.push('\n');
            out
        });
        changes.push(Change::Upsert {
            path: RepoPath::new(writer::SHARED)?,
            kind: EntryKind::File,
            blob: repo.put_blob(shared.as_bytes())?,
        });
    }
    let root =
        repo.create_changeset(CreateChangeset::new(vec![], changes, "simulation", "root"))?;
    let names: BTreeSet<&str> = config
        .writers
        .iter()
        .map(|spec| spec.ref_name.as_str())
        .collect();
    for name in names {
        repo.update_ref(name, UpdateRef::new(None, root.id))?;
    }
    Ok(root.id)
}

/// Every ref of `repo`, by name, for the model's comparison.
fn refs_of(repo: &Repository) -> BTreeMap<String, (ObjectId, u64)> {
    repo.list_refs(&crate::ListRefs::new(), u32::MAX)
        .map(|page| {
            page.refs
                .into_iter()
                .map(|value| (value.name, (value.target, value.version)))
                .collect()
        })
        .unwrap_or_default()
}

#[cfg(test)]
mod test;
