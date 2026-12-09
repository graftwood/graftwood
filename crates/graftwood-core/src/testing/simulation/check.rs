//! The model the harness keeps beside the repository, and the invariants it checks
//! against it after every step.

use std::collections::{BTreeMap, HashMap, HashSet};

use graftwood_proto::{EntryKind, ObjectId};

use super::types::{Invariant, Report};
use super::writer::Event;
use crate::{Repository, Result};

type Broken = (Invariant, String);

/// What the harness believes about the repository, from what writers were told.
#[derive(Debug)]
pub(super) struct Model {
    /// Each ref's target and version.
    pub(super) refs: BTreeMap<String, (ObjectId, u64)>,
    /// The `(ref, expected)` pairs a successful update has used: a ref leaves the
    /// `expected` it held, and never holds it again, so each is used at most once.
    winners: HashSet<(String, ObjectId)>,
    /// Changesets whose parents, trees, and blobs have been checked, with their log
    /// position. They are immutable, so one check is enough.
    verified: HashMap<ObjectId, u64>,
    trees: HashSet<ObjectId>,
    pub(super) log_len: usize,
}

impl Model {
    pub(super) fn new(repo: &Repository, _root: ObjectId) -> Self {
        Self {
            refs: super::refs_of(repo),
            winners: HashSet::new(),
            verified: HashMap::new(),
            trees: HashSet::new(),
            log_len: repo.log_len(),
        }
    }

    /// Applies what a step did, checking the invariants about its answer.
    pub(super) fn apply(
        &mut self,
        event: &Event,
        sharing: usize,
        report: &mut Report,
    ) -> std::result::Result<(), Broken> {
        match event {
            Event::Progress => Ok(()),
            Event::Moved {
                name,
                expected,
                new,
                version,
            } => {
                let previous = self.previous(name);
                if *version != previous.1 + 1 {
                    return Err((
                        Invariant::RefVersion,
                        format!(
                            "{name} moved from version {} to {version}, not {}",
                            previous.1,
                            previous.1 + 1
                        ),
                    ));
                }
                if let Some(expected) = expected {
                    if !self.winners.insert((name.clone(), *expected)) {
                        return Err((
                            Invariant::OneWinner,
                            format!("two updates of {name} from {expected} both succeeded"),
                        ));
                    }
                    if *expected != previous.0 {
                        return Err((
                            Invariant::RefVersion,
                            format!("{name} moved although it did not hold {expected}"),
                        ));
                    }
                }
                self.refs.insert(name.clone(), (*new, *version));
                report.moves += 1;
                Ok(())
            }
            Event::Lost { name } => {
                if sharing == 1 {
                    return Err((
                        Invariant::Independent,
                        format!("a writer alone on {name} lost a race"),
                    ));
                }
                report.conflicts += 1;
                Ok(())
            }
            Event::Landed {
                name,
                landed,
                version,
                moved,
            } => {
                let previous = self.previous(name);
                let expected = previous.1 + u64::from(*moved);
                if *version != expected {
                    return Err((
                        Invariant::RefVersion,
                        format!("landing on {name} left version {version}, not {expected}"),
                    ));
                }
                if *moved {
                    self.refs.insert(name.clone(), (*landed, *version));
                    report.moves += 1;
                }
                Ok(())
            }
        }
    }

    /// A landing that failed was found in the log `count` times: if once, it took effect,
    /// and the ref must have moved by exactly one.
    pub(super) fn settle_landing(
        &mut self,
        repo: &Repository,
        name: &str,
        count: usize,
    ) -> std::result::Result<(), Broken> {
        if count == 0 {
            return Ok(());
        }
        let now = repo.get_ref(name).map_err(|error| unexpected(&error))?;
        let previous = self.previous(name);
        if now.version != previous.1 + 1 {
            return Err((
                Invariant::RefVersion,
                format!(
                    "a landing took effect but {name} went from version {} to {}",
                    previous.1, now.version
                ),
            ));
        }
        self.refs.insert(name.to_owned(), (now.target, now.version));
        Ok(())
    }

    fn previous(&self, name: &str) -> (ObjectId, u64) {
        self.refs
            .get(name)
            .copied()
            .unwrap_or((ObjectId::from_bytes([0; 32]), 0))
    }

    /// Checks the repository against the model.
    pub(super) fn check(&mut self, repo: &Repository) -> std::result::Result<(), Broken> {
        let actual = super::refs_of(repo);
        if actual != self.refs {
            return Err((
                Invariant::RefVersion,
                format!(
                    "the refs are {actual:?}, but the writers were told {:?}",
                    self.refs
                ),
            ));
        }
        for (target, _) in actual.values() {
            self.verify(repo, *target)
                .map_err(|error| (Invariant::Reachable, error.to_string()))?;
        }
        let log_len = repo.log_len();
        if log_len < self.log_len || log_len > self.log_len + 2 {
            return Err((
                Invariant::LogOrder,
                format!(
                    "the log went from {} to {log_len} records in one step",
                    self.log_len
                ),
            ));
        }
        self.log_len = log_len;
        let mut seen = HashSet::new();
        for lsn in self.verified.values() {
            if *lsn == 0
                || usize::try_from(*lsn).map_or(true, |lsn| lsn > log_len)
                || !seen.insert(*lsn)
            {
                return Err((
                    Invariant::LogOrder,
                    format!("position {lsn} is repeated or outside the log of {log_len}"),
                ));
            }
        }
        Ok(())
    }

    /// Checks a changeset, everything it descends from, and every tree and blob they hold.
    fn verify(&mut self, repo: &Repository, start: ObjectId) -> Result<()> {
        let mut stack = vec![start];
        while let Some(id) = stack.pop() {
            if self.verified.contains_key(&id) {
                continue;
            }
            let record = repo.changeset(id)?;
            stack.extend(record.changeset.parents.iter().copied());
            self.verify_tree(repo, record.info.root_tree)?;
            self.verified.insert(id, record.info.lsn);
        }
        Ok(())
    }

    fn verify_tree(&mut self, repo: &Repository, root: ObjectId) -> Result<()> {
        let mut stack = vec![root];
        while let Some(id) = stack.pop() {
            if !self.trees.insert(id) {
                continue;
            }
            for entry in repo.tree(id)? {
                if entry.kind == EntryKind::Tree {
                    stack.push(entry.id);
                } else if !repo.contains_object(entry.id)? {
                    return Err(crate::Error::NotFound(entry.id));
                }
            }
        }
        Ok(())
    }
}

fn unexpected(error: &crate::Error) -> Broken {
    (Invariant::Unexpected, error.to_string())
}

/// How many changesets on the first-parent history of `name` carry the message `tag`.
pub(super) fn landed_count(repo: &Repository, name: &str, tag: &str) -> Result<usize> {
    let tip = repo.get_ref(name)?.target;
    let page = repo.log(tip, None, Some(10_000))?;
    Ok(page
        .changesets
        .iter()
        .filter(|summary| summary.message == tag)
        .count())
}
