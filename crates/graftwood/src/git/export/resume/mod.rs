//! Deciding where an export continues.
//!
//! The only state is the branch and the notes beside it: the branch's tip
//! commit has a note naming the changeset it was exported from, and the export
//! continues with the changesets after that one on the ref's first-parent line.
//!
//! | The branch | Its tip's note | What happens |
//! | --- | --- | --- |
//! | does not exist | n/a | the whole line is pending |
//! | exists | names a changeset on the ref's line | what follows it is pending |
//! | exists | names a changeset not on the line (or unknown) | `ExportDiverged` |
//! | exists | there is none | everything is rebuilt; ids are deterministic, so the run succeeds only if it reaches the tip (the loop checks) |

use graftwood_core::{ChangesetSummary, LogRequest, ObjectId};

use crate::git::Reader;
use crate::git::export::notes::{self, NOTES_REF};
use crate::{Error, Result, ServerClient};

/// How many changesets one `Log` page asks for.
const PAGE: u32 = 1000;

/// Where an export starts.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Start {
    /// The ref's target when the export began.
    pub(crate) tip: ObjectId,
    /// The branch's commit when the export began: the value its final update
    /// expects. `None` when the branch does not exist.
    pub(crate) branch_tip: Option<String>,
    /// The notes reference's commit when the export began, likewise.
    pub(crate) notes_tip: Option<String>,
    /// The changeset the branch's tip was exported from. `None` when the
    /// branch does not exist or its tip has no note.
    pub(crate) after: Option<ObjectId>,
    /// Whether the branch exists but its tip has no note, so the export starts
    /// from the root and must end at a commit that has the tip as an ancestor.
    pub(crate) recompute: bool,
    /// The changesets to export, oldest first.
    pub(crate) pending: Vec<ChangesetSummary>,
}

/// Finds where exporting `ref_name` onto `branch` (a full `refs/heads/...`
/// name) continues.
///
/// # Errors
///
/// Returns [`Error::ExportRefMissing`] when the ref does not exist,
/// [`Error::ExportDiverged`] as the table above says, [`Error::Server`] when
/// the server fails otherwise, and [`Error::GitFailed`] or
/// [`Error::BadGitObject`] when git or its notes cannot be read.
pub(crate) fn resume(
    client: &ServerClient,
    reader: &Reader,
    ref_name: &str,
    branch: &str,
) -> Result<Start> {
    let tip = match client.get_ref(ref_name) {
        Ok(value) => value.target,
        Err(Error::Server { code, .. }) if code == "NotFound" => {
            return Err(Error::ExportRefMissing {
                ref_name: ref_name.to_owned(),
            });
        }
        Err(error) => return Err(error),
    };
    let branch_tip = reader.ref_value(branch)?;
    let notes_tip = reader.ref_value(NOTES_REF)?;
    let mut start = Start {
        tip,
        branch_tip: branch_tip.clone(),
        notes_tip,
        after: None,
        recompute: false,
        pending: Vec::new(),
    };
    let Some(commit) = branch_tip else {
        start.pending = log(client, tip, None, PAGE)?;
        return Ok(start);
    };
    let Some(note) = notes::read(reader, &commit)? else {
        start.recompute = true;
        start.pending = log(client, tip, None, PAGE)?;
        return Ok(start);
    };
    let diverged = |reason: String| Error::ExportDiverged {
        branch: branch.to_owned(),
        commit: commit.clone(),
        reason,
    };
    start.pending = match log(client, tip, Some(note.changeset), PAGE) {
        Ok(pending) => pending,
        Err(Error::Server { code, .. }) if code == "NotOnFirstParentLine" || code == "NotFound" => {
            return Err(diverged(format!(
                "was exported from changeset {}, which is not on the first-parent line of {ref_name}",
                note.changeset
            )));
        }
        Err(error) => return Err(error),
    };
    start.after = Some(note.changeset);
    Ok(start)
}

/// The changesets from `from` back to, not including, `until` (or the root),
/// oldest first, read a page at a time.
fn log(
    client: &ServerClient,
    from: ObjectId,
    until: Option<ObjectId>,
    page: u32,
) -> Result<Vec<ChangesetSummary>> {
    let mut newest_first = Vec::new();
    let mut next = Some(from);
    while let Some(from) = next {
        let mut request = LogRequest::new(from);
        request.until = until;
        request.limit = Some(page);
        let page = client.log(&request)?;
        newest_first.extend(page.changesets);
        next = page.next;
    }
    newest_first.reverse();
    Ok(newest_first)
}

#[cfg(test)]
mod test;
