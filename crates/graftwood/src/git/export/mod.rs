//! Exporting a ref's history as git commits.
//!
//! [`export`] reads the ref's first-parent history and writes one commit per
//! changeset into a git repository, in order, through a [`Writer`]:
//!
//! - [`plan`] decides, as a pure function of one changeset, what its commit
//!   is: an existing commit to reuse or the steps that build a new one.
//! - [`notes`] keeps the commit-to-changeset map in the repository, and
//!   [`resume`] finds where an export continues from it.
//!
//! The ref is exported in windows of up to [`Settings::window`] changesets or
//! [`WINDOW_BYTES`] of blobs. Each window is written by one `fast-import`
//! child to a scratch reference, and then the branch and the notes reference
//! are moved by compare-and-swap, branch first. A killed export therefore
//! loses at most the window it was in, and a lost race starts over from what
//! the winner wrote. When the branch's tip has no note the export rebuilds
//! from the root in one window and moves the branch only if the tip is an
//! ancestor of the result, so a branch someone else committed to is never
//! rewritten.

pub(crate) mod notes;
mod plan;
mod resume;
mod types;

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};

use graftwood_core::{EntryKind, ObjectId, ObjectKind, RepoPath};

use self::notes::{NOTES_REF, Note};
use self::plan::{Build, Known, Planned, Step, plan, snapshot_steps};
use self::resume::{Start, resume};
use crate::commands::{unique, verified, walk_trees};
use crate::git::commit;
use crate::git::writer::{Content, Mark, NewCommit, Op, Parent, Writer, update_ref};
use crate::git::{Kind, Reader};
use crate::{Error, Result, ServerClient};

#[cfg(test)]
pub(crate) use plan::Skip;
pub(crate) use plan::{Options, Reason};
pub(crate) use types::DEFAULT_WINDOW;
pub(crate) use types::{Settings, Summary};

/// A skipped path, for tests of what reports it.
#[cfg(test)]
pub(crate) fn skip(path: &str, reason: Reason) -> Skip {
    Skip {
        path: path.to_owned(),
        reason,
    }
}

/// Blob bytes in one window, once passed the window closes.
const WINDOW_BYTES: usize = 64 << 20;

/// Blobs asked of the server in one request.
const BLOB_BATCH: usize = 256;

/// How many times a lost race is run again before giving up.
const ATTEMPTS: usize = 10;

/// Exports `settings.ref_name` into the git repository at `repo`.
///
/// # Errors
///
/// Returns [`Error::ExportRefMissing`] when the ref does not exist,
/// [`Error::ExportDiverged`] when the branch or its notes do not match the
/// ref's history, [`Error::SkipsRefused`] for `--strict`, [`Error::RefRaced`]
/// when the branch kept moving, [`Error::GitFailed`] or
/// [`Error::BadGitObject`] when git cannot be read or written, and
/// [`Error::Server`] or [`Error::Request`] for the server.
pub(crate) fn export(client: &ServerClient, repo: &Path, settings: &Settings) -> Result<Summary> {
    let reader = RefCell::new(Reader::open(repo)?);
    let branch = format!("refs/heads/{}", settings.branch);
    for _ in 0..ATTEMPTS {
        let start = resume(client, &reader.borrow(), &settings.ref_name, &branch)?;
        if start.pending.is_empty() {
            return Ok(up_to_date(&start, settings));
        }
        if settings.strict || settings.dry_run {
            let surveyed = survey(client, &reader, settings, &start)?;
            if settings.strict && !surveyed.skips.is_empty() {
                return Err(Error::SkipsRefused {
                    count: surveyed.skips.len(),
                });
            }
            if settings.dry_run {
                return Ok(surveyed);
            }
        }
        if let Some(summary) = run(client, repo, &reader, settings, &branch, &start)? {
            return Ok(summary);
        }
    }
    Err(Error::RefRaced { ref_name: branch })
}

/// The summary of an export that has nothing to do.
fn up_to_date(start: &Start, settings: &Settings) -> Summary {
    Summary {
        ref_tip: start.tip,
        changesets: 0,
        built: 0,
        reused: 0,
        unchanged: 0,
        skips: Vec::new(),
        branch_tip: start.branch_tip.clone(),
        recomputed: false,
        dry_run: settings.dry_run,
    }
}

/// What the next changeset's commit follows, as far as reusing a commit needs
/// to know.
#[derive(Clone)]
enum Expect {
    /// Nothing: the next commit is a root.
    Root,
    /// A commit whose id is known.
    Id(String),
    /// A commit just written whose id has not been read back.
    Unknown,
}

/// Plans every pending changeset without writing, for `--dry-run` and
/// `--strict`.
fn survey(
    client: &ServerClient,
    reader: &RefCell<Reader>,
    settings: &Settings,
    start: &Start,
) -> Result<Summary> {
    let mut summary = up_to_date(start, settings);
    summary.recomputed = start.recompute;
    let mut expect = initial(start);
    for pending in &start.pending {
        let record = client.changeset(pending.id)?;
        summary.changesets += 1;
        let held = |id: &str| holds(reader, id);
        let fit = |id: &str| fits(reader, &expect, id);
        let known = Known {
            held: &held,
            fits: &fit,
            extra_parents: &[],
        };
        match plan(&record.changeset, &settings.options, &known) {
            Planned::Reuse(commit) => {
                summary.reused += 1;
                expect = Expect::Id(commit);
            }
            Planned::Build(build) => {
                summary.built += 1;
                summary.skips.extend(build.skips);
                expect = Expect::Unknown;
            }
            Planned::Nothing => summary.unchanged += 1,
        }
    }
    Ok(summary)
}

fn initial(start: &Start) -> Expect {
    match (&start.branch_tip, start.recompute) {
        (Some(tip), false) => Expect::Id(tip.clone()),
        _ => Expect::Root,
    }
}

/// Whether the repository holds a commit with this id.
fn holds(reader: &RefCell<Reader>, id: &str) -> bool {
    matches!(
        reader.borrow_mut().object(id),
        Ok(Some(object)) if object.kind == Kind::Commit
    )
}

/// Whether the commit `id` can follow what `expect` names unchanged.
fn fits(reader: &RefCell<Reader>, expect: &Expect, id: &str) -> bool {
    let object = match reader.borrow_mut().object(id) {
        Ok(Some(object)) if object.kind == Kind::Commit => object,
        _ => return false,
    };
    let Ok(parsed) = commit::parse(id, &object.bytes) else {
        return false;
    };
    match expect {
        Expect::Root => parsed.parents.is_empty(),
        Expect::Id(parent) => parsed.parents.first() == Some(parent),
        Expect::Unknown => false,
    }
}

/// A commit written in the current window, waiting for its id.
struct Written {
    /// The commit, by mark or id.
    commit: Parent,
    /// The changeset it was exported from.
    changeset: ObjectId,
    /// That changeset's position in the log.
    lsn: u64,
    /// The note's lines after the first two.
    entries: BTreeMap<String, String>,
}

/// Writes the pending changesets window by window. Returns `None` when the
/// branch moved under it and the export must start over.
fn run(
    client: &ServerClient,
    repo: &Path,
    reader: &RefCell<Reader>,
    settings: &Settings,
    branch: &str,
    start: &Start,
) -> Result<Option<Summary>> {
    let mut summary = up_to_date(start, settings);
    summary.recomputed = start.recompute;
    let mut branch_tip = start.branch_tip.clone();
    let mut notes_tip = start.notes_tip.clone();
    // What the next commit follows: nothing for a root.
    let mut previous: Option<Parent> = match initial(start) {
        Expect::Id(id) => Some(Parent::Commit(id)),
        _ => None,
    };
    let mut exported: HashMap<ObjectId, Parent> = HashMap::new();
    // Rebuilding from the root is one window: the branch may not move until
    // the history has caught up with its tip.
    let limit = if start.recompute {
        usize::MAX
    } else {
        settings.window
    };
    let mut rest = start.pending.as_slice();
    while !rest.is_empty() {
        let mut writer = Writer::open(repo, &scratch_name())?;
        let mut blobs: HashMap<ObjectId, Mark> = HashMap::new();
        let mut bytes = 0;
        let mut written: Vec<Written> = Vec::new();
        let mut taken = 0;
        for pending in rest {
            if taken >= limit || bytes >= WINDOW_BYTES {
                break;
            }
            taken += 1;
            let record = client.changeset(pending.id)?;
            summary.changesets += 1;
            let extra_parents = resolve_parents(&mut writer, &exported, &record.changeset.parents)?;
            let expect = match &previous {
                None => Expect::Root,
                Some(Parent::Commit(id)) => Expect::Id(id.clone()),
                Some(Parent::Mark(_)) => Expect::Unknown,
            };
            let held = |id: &str| holds(reader, id);
            let fit = |id: &str| fits(reader, &expect, id);
            let known = Known {
                held: &held,
                fits: &fit,
                extra_parents: &extra_parents,
            };
            let mut entries = record.changeset.metadata.clone();
            let commit = match plan(&record.changeset, &settings.options, &known) {
                Planned::Nothing => {
                    summary.unchanged += 1;
                    continue;
                }
                Planned::Reuse(id) => {
                    summary.reused += 1;
                    Parent::Commit(id)
                }
                Planned::Build(build) => {
                    summary.built += 1;
                    let steps = if settings.verify {
                        verified_steps(client, record.info.root_tree, &settings.options)?
                    } else {
                        build.steps.clone()
                    };
                    bytes += send_blobs(client, &mut writer, &steps, &mut blobs)?;
                    let mark = write_commit(&mut writer, &build, &steps, &blobs, previous.clone())?;
                    entries.extend(build.extra.clone());
                    summary.skips.extend(build.skips);
                    Parent::Mark(mark)
                }
            };
            previous = Some(commit.clone());
            exported.insert(pending.id, commit.clone());
            written.push(Written {
                commit,
                changeset: pending.id,
                lsn: pending.lsn,
                entries,
            });
        }
        rest = &rest[taken..];
        if written.is_empty() {
            writer.finish()?;
            continue;
        }
        let tips = Tips {
            branch,
            branch_tip: branch_tip.as_deref(),
            notes_tip: notes_tip.as_deref(),
            recompute: start.recompute,
        };
        let Some((tip, notes)) =
            close_window(reader, repo, writer, &written, &mut exported, &tips)?
        else {
            return Ok(None);
        };
        previous = Some(Parent::Commit(tip.clone()));
        branch_tip = Some(tip);
        notes_tip = Some(notes);
    }
    summary.branch_tip = branch_tip;
    Ok(Some(summary))
}

/// A scratch reference name no other window in any process is using: the
/// process id, and a count for the windows of one process.
fn scratch_name() -> String {
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    format!(
        "export-{}-{}",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    )
}

/// The second and later parents of a changeset as commit ids, `None` for one
/// that was not exported in this run.
fn resolve_parents(
    writer: &mut Writer,
    exported: &HashMap<ObjectId, Parent>,
    parents: &[ObjectId],
) -> Result<Vec<Option<String>>> {
    parents
        .iter()
        .skip(1)
        .map(|parent| match exported.get(parent) {
            Some(Parent::Commit(id)) => Ok(Some(id.clone())),
            Some(Parent::Mark(mark)) => writer.id(*mark).map(Some),
            None => Ok(None),
        })
        .collect()
}

/// The steps that rebuild a changeset's whole snapshot, for `--verify`.
fn verified_steps(
    client: &ServerClient,
    root_tree: ObjectId,
    options: &Options,
) -> Result<Vec<Step>> {
    let mut files = Vec::new();
    for (path, kind, blob) in walk_trees(client, root_tree, &[])? {
        let path = RepoPath::new(path).map_err(graftwood_core::Error::from)?;
        files.push((path, kind, blob));
    }
    let files: Vec<(RepoPath, EntryKind, ObjectId)> = files;
    Ok(snapshot_steps(&files, options).0)
}

/// Fetches the blobs the steps set that this window has not sent yet and
/// writes them. Returns how many bytes that was.
fn send_blobs(
    client: &ServerClient,
    writer: &mut Writer,
    steps: &[Step],
    blobs: &mut HashMap<ObjectId, Mark>,
) -> Result<usize> {
    let wanted = unique(steps.iter().filter_map(|step| match step {
        Step::Set { blob, .. } if !blobs.contains_key(blob) => Some(*blob),
        _ => None,
    }));
    let mut total = 0;
    for batch in wanted.chunks(BLOB_BATCH) {
        let fetched = client.fetch_objects(batch)?;
        let found = verified(&fetched, ObjectKind::Blob, batch)?;
        for id in batch {
            let body = found.get(id).copied().unwrap_or_default();
            blobs.insert(*id, writer.blob(body)?);
            total += body.len();
        }
    }
    Ok(total)
}

/// Writes the commit for a built changeset and returns its mark.
fn write_commit(
    writer: &mut Writer,
    build: &Build,
    steps: &[Step],
    blobs: &HashMap<ObjectId, Mark>,
    parent: Option<Parent>,
) -> Result<Mark> {
    let ops: Vec<Op<'_>> = steps
        .iter()
        .map(|step| match step {
            Step::DeleteAll => Op::DeleteAll,
            Step::Delete(path) => Op::Delete(path),
            Step::Set { mode, blob, path } => Op::Modify {
                mode,
                // `send_blobs` wrote every blob a step names.
                content: blobs
                    .get(blob)
                    .copied()
                    .map_or(Content::Inline(b""), Content::Blob),
                path,
            },
        })
        .collect();
    let merged: Vec<Parent> = build
        .merged
        .iter()
        .map(|id| Parent::Commit(id.clone()))
        .collect();
    writer.commit(&NewCommit {
        author: &build.idents.author,
        committer: &build.idents.committer,
        encoding: build.encoding.as_deref(),
        message: build.message.as_bytes(),
        parent,
        merged: &merged,
        ops: &ops,
    })
}

/// The values the branch and the notes reference held when the export began.
struct Tips<'a> {
    /// The full branch name.
    branch: &'a str,
    branch_tip: Option<&'a str>,
    notes_tip: Option<&'a str>,
    recompute: bool,
}

/// Reads back the ids of a window's commits, adds their notes, ends the
/// writer, and moves the branch and then the notes reference. Returns the new
/// branch tip and notes commit, or `None` when either moved first.
fn close_window(
    reader: &RefCell<Reader>,
    repo: &Path,
    mut writer: Writer,
    written: &[Written],
    exported: &mut HashMap<ObjectId, Parent>,
    tips: &Tips<'_>,
) -> Result<Option<(String, String)>> {
    let mut resolved: HashMap<Mark, String> = HashMap::new();
    let mut entries: Vec<(Parent, Note)> = Vec::new();
    let mut tip = String::new();
    for item in written {
        tip = match &item.commit {
            Parent::Commit(id) => id.clone(),
            Parent::Mark(mark) => {
                let id = writer.id(*mark)?;
                resolved.insert(*mark, id.clone());
                id
            }
        };
        let note = Note {
            changeset: item.changeset,
            lsn: item.lsn,
            entries: item.entries.clone(),
        };
        entries.push((item.commit.clone(), note));
    }
    let seconds = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| elapsed.as_secs());
    let notes_mark = notes::write(&mut writer, tips.notes_tip, &entries, seconds)?;
    let notes_id = writer.id(notes_mark)?;
    writer.finish()?;
    // The marks died with the writer; what they named is now an id.
    for parent in exported.values_mut() {
        if let Parent::Mark(mark) = parent
            && let Some(id) = resolved.get(mark)
        {
            *parent = Parent::Commit(id.clone());
        }
    }
    if tips.recompute
        && let Some(old) = tips.branch_tip
        && !reader.borrow().is_ancestor(old, &tip)?
    {
        return Err(Error::ExportDiverged {
            branch: tips.branch.to_owned(),
            commit: old.to_owned(),
            reason: "is not an ancestor of the history rebuilt from the ref, so the branch \
                     was not written by this export"
                .to_owned(),
        });
    }
    if !swap(repo, reader, tips.branch, &tip, tips.branch_tip)?
        || !swap(repo, reader, NOTES_REF, &notes_id, tips.notes_tip)?
    {
        return Ok(None);
    }
    Ok(Some((tip, notes_id)))
}

/// Moves `name` from `old` to `new`. Returns `false` when another writer
/// moved it first, and the error when the update failed for any other reason.
fn swap(
    repo: &Path,
    reader: &RefCell<Reader>,
    name: &str,
    new: &str,
    old: Option<&str>,
) -> Result<bool> {
    match update_ref(repo, name, new, old) {
        Ok(()) => Ok(true),
        Err(error) => {
            if reader.borrow().ref_value(name)?.as_deref() == old {
                Err(error)
            } else {
                Ok(false)
            }
        }
    }
}

#[cfg(test)]
mod test;
