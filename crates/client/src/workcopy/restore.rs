//! Discarding local changes to tracked files.

use super::checkout::write_file;
use super::scan::WorkChange;
use super::state::WorkingCopy;
use super::{Result, WorkError};
use crate::fetch::{ObjectSource, Remote};

fn within(path: &str, selection: &str) -> bool {
    let selection = selection.trim_matches('/');
    path == selection || path.starts_with(&format!("{selection}/"))
}

impl WorkingCopy {
    /// Put the named tracked files (or everything under a named directory)
    /// back as they are in the base, discarding edits and bringing back
    /// deleted files. Returns the paths that were restored. Untracked files
    /// are never touched. A name that matches no change is an error, so a
    /// typo does not look like success.
    pub fn restore<S: ObjectSource>(
        &mut self,
        remote: &mut Remote<'_, S>,
        paths: &[String],
    ) -> Result<Vec<String>> {
        if paths.is_empty() {
            return Err(WorkError::Refused(
                "name the files or directories to restore".into(),
            ));
        }
        let status = self.status()?;
        let tracked = self.tracked()?;
        let mut restored = Vec::new();
        for selection in paths {
            let mut matched_tracked = false;
            for row in tracked.iter().filter(|t| within(&t.path, selection)) {
                matched_tracked = true;
                let changed = status
                    .changes
                    .iter()
                    .any(|c| c.path() == row.path && !matches!(c, WorkChange::Added { .. }));
                if !changed {
                    continue;
                }
                let blob = remote.blob(&row.blob)?;
                let fresh = write_file(&self.root, &row.path, row.mode, blob.content())?;
                self.upsert(&fresh)?;
                restored.push(row.path.clone());
            }
            if !matched_tracked {
                return Err(WorkError::Refused(format!(
                    "{selection} is not a tracked file or directory (a new file is not restored: delete it instead)"
                )));
            }
        }
        restored.sort();
        restored.dedup();
        Ok(restored)
    }
}
