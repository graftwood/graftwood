//! The map from commits to changesets, kept in the git repository.
//!
//! `refs/notes/graftwood` holds one note per exported commit, in the form
//!
//! ```text
//! changeset <64-hex id>
//! lsn <n>
//! <metadata key>: <value>       (one line per entry, in key order)
//! ```
//!
//! The first line is the map. The rest is what git has no field for, so `git
//! log --notes=graftwood` shows it. Newlines and backslashes in a value are
//! written as `\n` and `\\`, and colons as `\c`, so nothing can end its line or
//! its key.
//!
//! Export reads one note, the branch tip's, to learn where to continue; it
//! never reads the whole reference. New notes go in as one commit per run.

use std::collections::BTreeMap;

use graftwood_core::ObjectId;

use crate::git::Reader;
use crate::git::writer::{Mark, NewCommit, Op, Parent, Writer};
use crate::{Error, Result};

/// The notes reference the map lives in.
pub(crate) const NOTES_REF: &str = "refs/notes/graftwood";

/// What a note says about one commit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Note {
    /// The changeset the commit was exported from.
    pub(crate) changeset: ObjectId,
    /// That changeset's position in the log.
    pub(crate) lsn: u64,
    /// The metadata and export lines that followed, by key.
    pub(crate) entries: BTreeMap<String, String>,
}

impl Note {
    /// The note as text.
    pub(crate) fn format(&self) -> String {
        let mut text = format!("changeset {}\nlsn {}\n", self.changeset, self.lsn);
        for (key, value) in &self.entries {
            text.push_str(&escape_key(key));
            text.push_str(": ");
            text.push_str(&escape(value));
            text.push('\n');
        }
        text
    }

    /// Reads a note written by [`Note::format`]. `commit` names the commit it
    /// was attached to, for the error message.
    ///
    /// # Errors
    ///
    /// Returns [`Error::BadGitObject`] when the first two lines are not a
    /// changeset id and a position, or a later line has no `: `.
    pub(crate) fn parse(commit: &str, text: &str) -> Result<Self> {
        let bad = |message: &str| Error::BadGitObject {
            id: commit.to_owned(),
            message: format!("its graftwood note {message}"),
        };
        let mut lines = text.lines();
        let changeset = lines
            .next()
            .and_then(|line| line.strip_prefix("changeset "))
            .and_then(|id| id.parse().ok())
            .ok_or_else(|| bad("does not start with `changeset <id>`"))?;
        let lsn = lines
            .next()
            .and_then(|line| line.strip_prefix("lsn "))
            .and_then(|n| n.parse().ok())
            .ok_or_else(|| bad("has no `lsn <n>` line"))?;
        let mut entries = BTreeMap::new();
        for line in lines {
            let (key, value) = line
                .split_once(": ")
                .ok_or_else(|| bad("has a line that is not `key: value`"))?;
            entries.insert(unescape(key), unescape(value));
        }
        Ok(Self {
            changeset,
            lsn,
            entries,
        })
    }
}

/// The note on `commit`, or `None` when it has none.
///
/// # Errors
///
/// Returns [`Error::GitFailed`] when git cannot be read and
/// [`Error::BadGitObject`] when the note is not in this module's form.
pub(crate) fn read(reader: &Reader, commit: &str) -> Result<Option<Note>> {
    reader
        .note(NOTES_REF, commit)?
        .map(|text| Note::parse(commit, &text))
        .transpose()
}

/// Adds `notes` to the notes reference with one commit through `writer` and
/// returns its mark. A note names its commit by mark when the writer made it. `parent` is the reference's current commit, or `None` when
/// it does not exist; `seconds` is the time to stamp on the commit.
///
/// # Errors
///
/// Returns [`Error::GitFailed`] when the writer has stopped.
pub(crate) fn write(
    writer: &mut Writer,
    parent: Option<&str>,
    notes: &[(Parent, Note)],
    seconds: u64,
) -> Result<Mark> {
    let texts: Vec<(&Parent, String)> = notes
        .iter()
        .map(|(commit, note)| (commit, note.format()))
        .collect();
    let ops: Vec<Op<'_>> = texts
        .iter()
        .map(|(commit, text)| Op::Note {
            commit,
            text: text.as_bytes(),
        })
        .collect();
    let ident = format!("Graftwood <graftwood@graftwood.invalid> {seconds} +0000");
    let reference = format!("{}-notes", writer.scratch());
    writer.commit_on(
        &reference,
        &NewCommit {
            author: &ident,
            committer: &ident,
            encoding: None,
            message: b"Notes added by graftwood export\n",
            parent: parent.map(|id| Parent::Commit(id.to_owned())),
            merged: &[],
            ops: &ops,
        },
    )
}

/// A value with backslash and newline written as `\\` and `\n`, so it cannot
/// end its line.
fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('\n', "\\n")
}

/// A key as [`escape`] writes a value, and colon as `\c`, so a key can never
/// contain the `: ` that ends it.
fn escape_key(text: &str) -> String {
    escape(text).replace(':', "\\c")
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c != '\\' {
            out.push(c);
            continue;
        }
        match chars.next() {
            Some('n') => out.push('\n'),
            Some('c') => out.push(':'),
            Some(other) => out.push(other),
            None => out.push('\\'),
        }
    }
    out
}

#[cfg(test)]
mod test;
