//! Line-level blame: which changeset last wrote each line of a file
//! (`docs/specs/graftwood-blame.md`).
//!
//! The file at the changeset is read, and the first-parent history of its path is walked newest
//! first: the changesets that changed the path, as `Log` by path lists them. Each is a *version* of
//! the file. For two consecutive versions the lines of the newer that also appear, in order, in the
//! older (a longest common subsequence of whole lines, [`diff::matching`]) are carried back to the
//! older version, and the lines that do not were written by the newer changeset. The walk ends when
//! every line has an owner: at the latest at the version that created the file, which owns whatever is
//! left.
//!
//! The cost is the number of versions of the path times the size of the file, and it does not depend on
//! the repository. Bounds keep it so: [`MAX_LINES`], [`MAX_BYTES`], [`MAX_VERSIONS`], and
//! [`MAX_EDITS`] for one comparison.

pub(crate) mod diff;

use graftwood_proto::{BlameResponse, BlameRun, EntryKind, ObjectId, RepoPath};

use crate::{Error, Repository, Result};

/// The most lines a file may have.
pub(crate) const MAX_LINES: usize = 100_000;

/// The most bytes a file may have.
pub(crate) const MAX_BYTES: usize = 16 << 20;

/// The most versions of a path that one blame walks.
pub(crate) const MAX_VERSIONS: usize = 5_000;

/// The most inserted-or-deleted lines between two versions that are compared line by line; past it
/// the newer version is treated as wholly rewritten.
pub(crate) const MAX_EDITS: usize = 1_000;

/// The file at `path` in `changeset`, or `None` when no file (a directory, a symlink, or nothing) is there.
fn file_at(
    repo: &Repository,
    changeset: ObjectId,
    path: &RepoPath,
) -> Result<Option<std::sync::Arc<[u8]>>> {
    match repo.stat(changeset, path) {
        Ok(entry) if matches!(entry.kind, EntryKind::File | EntryKind::Executable) => {
            Ok(Some(repo.read_file(changeset, path)?))
        }
        Ok(_) | Err(Error::NoSuchPath { .. }) => Ok(None),
        Err(error) => Err(error),
    }
}

/// The lines of `bytes`, each with its terminator.
fn lines_of(bytes: &[u8]) -> Vec<&[u8]> {
    bytes.split_inclusive(|byte| *byte == b'\n').collect()
}

/// Blames the file at `path` in `changeset`.
///
/// # Errors
///
/// Returns [`Error::NotFound`] when `changeset` is not a changeset, [`Error::NoSuchPath`] when no file
/// lives at `path` (a directory or a symlink does not count), [`Error::Malformed`] for a file with a
/// NUL byte, and [`Error::LimitExceeded`] past [`MAX_BYTES`], [`MAX_LINES`], or [`MAX_VERSIONS`].
pub(crate) fn blame(
    repo: &Repository,
    changeset: ObjectId,
    path: &RepoPath,
) -> Result<BlameResponse> {
    let text = file_at(repo, changeset, path)?.ok_or_else(|| Error::NoSuchPath {
        changeset,
        path: path.clone(),
    })?;
    if text.len() > MAX_BYTES {
        return Err(Error::LimitExceeded {
            limit: MAX_BYTES as u64,
        });
    }
    if text.contains(&0) {
        return Err(Error::Malformed {
            what: "file",
            reason: "it holds a NUL byte, and blame is for text",
        });
    }
    let final_lines = lines_of(&text);
    if final_lines.len() > MAX_LINES {
        return Err(Error::LimitExceeded {
            limit: MAX_LINES as u64,
        });
    }

    let versions = versions_of(repo, changeset, path)?;
    // `live` pairs each line of the final file not yet owned with its position in the version under
    // comparison.
    let mut live: Vec<(usize, usize)> = (0..final_lines.len()).map(|at| (at, at)).collect();
    let mut owners: Vec<Option<ObjectId>> = vec![None; final_lines.len()];
    let mut current = text.clone();
    for (at, version) in versions.iter().enumerate() {
        let older = match versions.get(at + 1) {
            Some(older) => file_at(repo, *older, path)?,
            None => None,
        };
        let Some(older) = older else {
            // The path did not exist before this version: it wrote everything that is left.
            for (line, _) in live.drain(..) {
                owners[line] = Some(*version);
            }
            break;
        };
        let (now, before) = (lines_of(&current), lines_of(&older));
        let mut carried: Vec<Option<usize>> = vec![None; now.len()];
        for (old, new) in diff::matching(&before, &now, MAX_EDITS) {
            carried[new] = Some(old);
        }
        let mut still = Vec::with_capacity(live.len());
        for (line, position) in live {
            match carried.get(position).copied().flatten() {
                Some(old) => still.push((line, old)),
                None => owners[line] = Some(*version),
            }
        }
        live = still;
        if live.is_empty() {
            break;
        }
        current = older;
    }
    Ok(response(&owners, changeset))
}

/// The changesets on the first-parent line of `changeset` that changed `path`, newest first.
fn versions_of(repo: &Repository, changeset: ObjectId, path: &RepoPath) -> Result<Vec<ObjectId>> {
    let mut versions = Vec::new();
    let mut from = changeset;
    loop {
        let page = repo.log_path(from, None, path, Some(1_000))?;
        versions.extend(page.changesets.iter().map(|summary| summary.id));
        if versions.len() > MAX_VERSIONS {
            return Err(Error::LimitExceeded {
                limit: MAX_VERSIONS as u64,
            });
        }
        match page.next {
            Some(next) => from = next,
            None => return Ok(versions),
        }
    }
}

/// A line count as the protocol's `u32`: a file has at most [`MAX_LINES`] lines, so it fits.
fn count(lines: usize) -> u32 {
    u32::try_from(lines).unwrap_or(u32::MAX)
}

/// The runs of consecutive lines with one owner. A line with no owner, which a finished walk does not
/// leave, is attributed to `fallback`, the changeset blamed.
fn response(owners: &[Option<ObjectId>], fallback: ObjectId) -> BlameResponse {
    let mut runs: Vec<BlameRun> = Vec::new();
    for (index, owner) in owners.iter().enumerate() {
        let owner = owner.unwrap_or(fallback);
        match runs.last_mut() {
            Some(run) if run.changeset == owner => run.lines += 1,
            _ => runs.push(BlameRun::new(count(index) + 1, 1, owner)),
        }
    }
    BlameResponse::new(count(owners.len()), runs)
}

#[cfg(test)]
mod test;
