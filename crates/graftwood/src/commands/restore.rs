//! `gw restore PATH...`: put named paths back to what the working copy's base holds.
//!
//! A tracked file's base content is the blob the working copy's state records for it, so
//! nothing is looked up in a tree: the blobs are fetched by id, verified, and written over
//! the changed or missing files, and a file added locally is removed. Every path is checked,
//! and every blob fetched and verified, before the first file is touched.

use std::collections::BTreeSet;
use std::path::Path;

use graftwood_core::{ObjectId, ObjectKind};

use super::{FETCH_BATCH, observe, unique, verified};
use crate::workcopy::{self, FileState};
use crate::{Error, Link, Result};

/// What `gw restore` did to one path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Restored {
    /// A changed or deleted file was written back from the base.
    File(String),
    /// A file added locally was removed.
    Removed(String),
}

/// Whether `path` is `under` or inside it, by whole components.
fn within(path: &str, under: &str) -> bool {
    path == under
        || path
            .strip_prefix(under)
            .is_some_and(|rest| rest.starts_with('/'))
}

/// Puts `paths` of the working copy at `root` back to its base.
///
/// # Errors
///
/// Returns [`Error::InvalidPath`] for a path that is not a repository path,
/// [`Error::UnsafePath`] for one in the state directory, [`Error::NothingToRestore`] for one
/// that names no tracked file and no local file (nothing is written for any path), and the
/// server's errors when a blob cannot be fetched, with the files unchanged.
pub(crate) fn restore(link: &Link, root: &Path, paths: &[String]) -> Result<Vec<Restored>> {
    let mut state = workcopy::load(root)?;
    let wanted: Vec<String> = paths
        .iter()
        .map(|path| {
            let path = graftwood_core::RepoPath::new(path.as_str())?;
            if path.as_str().eq_ignore_ascii_case(workcopy::STATE_DIR)
                || path
                    .components()
                    .next()
                    .is_some_and(|first| first.eq_ignore_ascii_case(workcopy::STATE_DIR))
            {
                return Err(Error::UnsafePath {
                    path: path.as_str().to_owned(),
                    reason: "the working copy's own state directory",
                });
            }
            Ok(path.as_str().to_owned())
        })
        .collect::<Result<_>>()?;

    let remote = crate::remote::working_copy_remote(root).unwrap_or_else(|| state.server.clone());
    let client = link.client(&remote);
    // `observe` brings the state it is given in line with the disk, which would make a
    // local edit look like the base. Ask it about a copy.
    let mut probe = state.clone();
    let changes = observe(&client, root, &mut probe)?.changes;

    let mut rewrite: BTreeSet<String> = BTreeSet::new();
    let mut delete: BTreeSet<String> = BTreeSet::new();
    for file in &changes.found {
        if file.added {
            if wanted.iter().any(|path| within(&file.path, path)) {
                delete.insert(file.path.clone());
            }
        } else if wanted.iter().any(|path| within(&file.path, path)) {
            rewrite.insert(file.path.clone());
        }
    }
    for path in &changes.deleted {
        if wanted.iter().any(|wanted| within(path, wanted)) {
            rewrite.insert(path.clone());
        }
    }
    // A path must name something: a tracked file or directory, or a local file.
    for path in &wanted {
        let tracked = state.files.keys().any(|file| within(file, path));
        let local = changes.found.iter().any(|file| within(&file.path, path));
        if !tracked && !local {
            return Err(Error::NothingToRestore { path: path.clone() });
        }
    }

    // Fetch and verify every blob before the first write.
    let mut plan: Vec<(String, FileState, Vec<u8>)> = Vec::new();
    let tracked: Vec<(&String, &FileState)> = rewrite
        .iter()
        .filter_map(|path| state.files.get_key_value(path))
        .collect();
    for batch in tracked.chunks(FETCH_BATCH) {
        let ids: Vec<ObjectId> = unique(batch.iter().map(|(_, file)| file.blob));
        let bytes = client.fetch_objects(&ids)?;
        let blobs = verified(&bytes, ObjectKind::Blob, &ids)?;
        for (path, file) in batch {
            let content = blobs.get(&file.blob).copied().unwrap_or_default().to_vec();
            plan.push(((*path).clone(), **file, content));
        }
    }

    let mut done = Vec::new();
    let checkout: Vec<workcopy::Checkout<'_>> = plan
        .iter()
        .map(|(path, file, bytes)| workcopy::Checkout {
            path,
            kind: file.kind,
            bytes,
            replace: true,
        })
        .collect();
    let written = workcopy::write_files(root, &checkout)?;
    for ((path, file, _), (size, mtime)) in plan.iter().zip(written) {
        state.files.insert(
            path.clone(),
            FileState {
                size,
                mtime,
                ..*file
            },
        );
        done.push(Restored::File(path.clone()));
    }
    for path in &delete {
        workcopy::remove_file(root, path)?;
        done.push(Restored::Removed(path.clone()));
    }
    workcopy::save(root, &mut state)?;
    done.sort_by(|a, b| name(a).cmp(name(b)));
    Ok(done)
}

fn name(restored: &Restored) -> &str {
    match restored {
        Restored::File(path) | Restored::Removed(path) => path,
    }
}

#[cfg(test)]
mod test;
