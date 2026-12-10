//! Deciding where an import continues.
//!
//! Nothing is stored outside the changesets: the ref's tip carries the git
//! commit it was imported from in `git.commit`, and the import continues with
//! the commits that follow it on the branch's first-parent line.
//!
//! | The ref | The branch | What happens |
//! | --- | --- | --- |
//! | does not exist | any | the whole first-parent line is pending |
//! | points at an imported changeset | still has its commit on the line | what follows it is pending |
//! | points at a changeset with no `git.commit` | any | `NotAnImportRef` |
//! | points at an imported changeset | no longer has its commit on the line | `Diverged` |

use graftwood_core::ObjectId;

use crate::git::commit;
use crate::git::export::notes::{NOTES_REF, Note};
use crate::git::plan::COMMIT_KEY;
use crate::git::{Kind, Reader};
use crate::{Error, Result, ServerClient};

/// Where an import starts.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Resume {
    /// The ref's target when the import began: the value every ref swap
    /// expects, and the parent of the first changeset created. `None` when
    /// the ref does not exist yet.
    pub(crate) expected: Option<ObjectId>,
    /// The git commit the ref's tip was imported from.
    pub(crate) after: Option<String>,
    /// The commits still to import, oldest first.
    pub(crate) pending: Vec<String>,
}

/// Finds where importing `branch_tip` into `ref_name` continues.
///
/// # Errors
///
/// Returns [`Error::NotAnImportRef`] or [`Error::Diverged`] as the table above
/// says, [`Error::Server`] when the server fails other than by not having the
/// ref, and [`Error::GitFailed`] or [`Error::BadGitObject`] when git cannot be
/// read.
pub(crate) fn resume(
    client: &ServerClient,
    reader: &mut Reader,
    ref_name: &str,
    branch_tip: &str,
) -> Result<Resume> {
    let tip = match client.get_ref(ref_name) {
        Ok(value) => value.target,
        Err(Error::Server { code, .. }) if code == "NotFound" => {
            return Ok(Resume {
                expected: None,
                after: None,
                pending: reader.first_parents(branch_tip, None)?,
            });
        }
        Err(error) => return Err(error),
    };
    let record = client.changeset(tip)?;
    let recorded = match record.changeset.metadata.get(COMMIT_KEY).cloned() {
        Some(recorded) => recorded,
        // A native tip that was exported: continue from the commit exported from it.
        None => exported_as(reader, branch_tip, tip)?.ok_or_else(|| Error::NotAnImportRef {
            ref_name: ref_name.to_owned(),
            tip,
        })?,
    };
    let diverged = || Error::Diverged {
        recorded: recorded.clone(),
        tip: branch_tip.to_owned(),
    };
    if reader.object(&recorded)?.is_none() || !reader.is_ancestor(&recorded, branch_tip)? {
        return Err(diverged());
    }
    let pending = reader.first_parents(branch_tip, Some(&recorded))?;
    if let Some(first) = pending.first() {
        // On the first-parent line, the next commit's first parent is the
        // recorded one; if it is not, the recorded commit was reached only
        // through a merged side branch.
        let object = reader
            .object(first)?
            .filter(|object| object.kind == Kind::Commit);
        let parent = object
            .map(|object| commit::parse(first, &object.bytes))
            .transpose()?
            .and_then(|commit| commit.parents.into_iter().next());
        if parent.as_deref() != Some(recorded.as_str()) {
            return Err(diverged());
        }
    }
    Ok(Resume {
        expected: Some(tip),
        after: Some(recorded),
        pending,
    })
}

/// The newest commit on the first-parent line of `branch_tip` whose note in `refs/notes/graftwood`
/// names `changeset`, or `None` when no commit does. Only annotated commits are read, from one
/// listing of the notes reference.
fn exported_as(reader: &Reader, branch_tip: &str, changeset: ObjectId) -> Result<Option<String>> {
    let annotated = reader.annotated(NOTES_REF)?;
    if annotated.is_empty() {
        return Ok(None);
    }
    for commit in reader.first_parents(branch_tip, None)?.iter().rev() {
        if !annotated.contains(commit) {
            continue;
        }
        let Some(text) = reader.note(NOTES_REF, commit)? else {
            continue;
        };
        if Note::parse(commit, &text)?.changeset == changeset {
            return Ok(Some(commit.clone()));
        }
    }
    Ok(None)
}

#[cfg(test)]
mod test;
