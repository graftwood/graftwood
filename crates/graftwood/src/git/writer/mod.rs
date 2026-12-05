//! The `git fast-import` child that writes objects into a repository.
//!
//! `docs/adr/0004-write-git-through-fast-import.md` records why: one
//! long-lived `git` process keeps the tree of the branch it is building in
//! memory, so a commit costs its changes, and it writes the object format the
//! repository has. A [`Writer`] sends blobs and commits to it, reads a
//! commit's id back with [`Writer::id`], and only ever updates *scratch*
//! references of its own; [`Writer::finish`] removes them, and
//! [`update_ref`] is what moves a real branch, by compare-and-swap.

use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Stdio};

use super::reader::{GIT, command, failed, git};
use crate::Result;

/// A name for an object the child has been sent, valid until it exits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct Mark(u64);

/// A commit to build on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Parent {
    /// A commit the repository already holds, by hex id.
    Commit(String),
    /// A commit sent earlier to this writer.
    Mark(Mark),
}

/// The contents of a file in a commit.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Content<'a> {
    /// A blob sent earlier to this writer.
    Blob(Mark),
    /// Bytes sent with the commit.
    Inline(&'a [u8]),
}

/// One change to the tree of a commit.
#[derive(Debug, Clone, Copy)]
pub(crate) enum Op<'a> {
    /// Start from an empty tree instead of the parent's.
    DeleteAll,
    /// Remove a file, or a directory with everything under it.
    Delete(&'a str),
    /// Set a path to a file, whatever was there before, even a directory.
    Modify {
        /// Git's octal mode: `100644`, `100755`, or `120000`.
        mode: &'a str,
        /// What the file holds.
        content: Content<'a>,
        /// The path from the root of the tree.
        path: &'a str,
    },
    /// Attach a note to a commit. Valid only in a commit on a notes reference.
    Note {
        /// The annotated commit: by mark when this writer made it, since git
        /// cannot yet find an object it has not finished writing.
        commit: &'a Parent,
        /// The note's text.
        text: &'a [u8],
    },
}

/// A commit to write.
#[derive(Debug, Clone)]
pub(crate) struct NewCommit<'a> {
    /// The author ident, `Name <email> <seconds> <±hhmm>`.
    pub(crate) author: &'a str,
    /// The committer ident, in the same form.
    pub(crate) committer: &'a str,
    /// The `encoding` header, when the message has one.
    pub(crate) encoding: Option<&'a str>,
    /// The message, byte for byte; nothing is added to it.
    pub(crate) message: &'a [u8],
    /// The first parent, or `None` for a root commit.
    pub(crate) parent: Option<Parent>,
    /// The second and later parents.
    pub(crate) merged: &'a [Parent],
    /// The changes to the first parent's tree.
    pub(crate) ops: &'a [Op<'a>],
}

/// A running `git fast-import` on one repository.
#[derive(Debug)]
pub(crate) struct Writer {
    repo: PathBuf,
    child: Child,
    stdin: Option<ChildStdin>,
    pending: Vec<u8>,
    stdout: BufReader<ChildStdout>,
    scratch: String,
    used: Vec<String>,
    next: u64,
}

impl Writer {
    /// Starts `git fast-import` on the repository at `repo`. Commits go to
    /// the scratch reference `refs/graftwood/<scratch>` unless a reference is
    /// named.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error::GitFailed`] when `git` cannot run or `repo` is not a
    /// repository.
    pub(crate) fn open(repo: &Path, scratch: &str) -> Result<Self> {
        git(repo, &["rev-parse", "--git-dir"])?;
        let mut child = command(GIT, repo, &["fast-import", "--quiet", "--done"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| failed("fast-import", format!("cannot run git: {error}")))?;
        let (Some(stdin), Some(stdout)) = (child.stdin.take(), child.stdout.take()) else {
            return Err(failed("fast-import", "no pipes".to_owned()));
        };
        Ok(Self {
            repo: repo.to_path_buf(),
            child,
            stdin: Some(stdin),
            pending: Vec::new(),
            stdout: BufReader::new(stdout),
            scratch: format!("refs/graftwood/{scratch}"),
            used: Vec::new(),
            next: 0,
        })
    }

    /// The scratch reference commits go to unless one is named.
    pub(crate) fn scratch(&self) -> &str {
        &self.scratch
    }

    /// Writes a blob and returns its mark.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error::GitFailed`] when the child has stopped.
    pub(crate) fn blob(&mut self, bytes: &[u8]) -> Result<Mark> {
        let mark = self.mark();
        self.queue(format!("blob\nmark :{}\n", mark.0).as_bytes());
        self.data(bytes);
        self.flush_if_large().map(|()| mark)
    }

    /// Writes a commit on the scratch reference and returns its mark.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error::GitFailed`] when the child has stopped.
    pub(crate) fn commit(&mut self, commit: &NewCommit<'_>) -> Result<Mark> {
        let reference = self.scratch.clone();
        self.commit_on(&reference, commit)
    }

    /// Writes a commit on another scratch reference, such as the one that
    /// builds a notes commit, and returns its mark.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error::GitFailed`] when the child has stopped.
    pub(crate) fn commit_on(&mut self, reference: &str, commit: &NewCommit<'_>) -> Result<Mark> {
        if !self.used.iter().any(|used| used == reference) {
            self.used.push(reference.to_owned());
        }
        let mark = self.mark();
        if commit.parent.is_none() {
            // A root commit starts from nothing even on a reference that
            // already holds a commit.
            self.queue(format!("reset {reference}\n").as_bytes());
        }
        let encoding = commit
            .encoding
            .map_or_else(String::new, |encoding| format!("encoding {encoding}\n"));
        let head = format!(
            "commit {reference}\nmark :{}\nauthor {}\ncommitter {}\n{encoding}",
            mark.0, commit.author, commit.committer
        );
        self.queue(head.as_bytes());
        self.data(commit.message);
        if let Some(parent) = &commit.parent {
            self.queue(format!("from {}\n", name(parent)).as_bytes());
        }
        for parent in commit.merged {
            self.queue(format!("merge {}\n", name(parent)).as_bytes());
        }
        for op in commit.ops {
            self.op(op);
        }
        self.flush_if_large().map(|()| mark)
    }

    /// The hex id git gave the object behind `mark`.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error::GitFailed`] when the child has stopped or does not know
    /// the mark.
    pub(crate) fn id(&mut self, mark: Mark) -> Result<String> {
        self.queue(format!("get-mark :{}\n", mark.0).as_bytes());
        self.flush()?;
        let mut line = String::new();
        let read = self
            .stdout
            .read_line(&mut line)
            .map_err(|error| failed("fast-import", format!("read failed: {error}")))?;
        if read == 0 {
            return Err(failed(
                "fast-import",
                self.stop_message("ended unexpectedly"),
            ));
        }
        Ok(line.trim().to_owned())
    }

    /// Ends the stream, waits for the child to write its objects, and removes
    /// the scratch references it made.
    ///
    /// # Errors
    ///
    /// Returns [`crate::Error::GitFailed`] when `git` rejected the stream.
    pub(crate) fn finish(mut self) -> Result<()> {
        self.queue(b"done\n");
        let sent = self.flush();
        // Closing the pipe lets the child see the end of its input.
        drop(self.stdin.take());
        let status = self
            .child
            .wait()
            .map_err(|error| failed("fast-import", error.to_string()))?;
        self.delete_scratch();
        sent?;
        if status.success() {
            Ok(())
        } else {
            Err(failed(
                "fast-import",
                self.stop_message("rejected the stream"),
            ))
        }
    }

    fn mark(&mut self) -> Mark {
        self.next += 1;
        Mark(self.next)
    }

    /// Adds to what the next [`Writer::flush`] sends.
    fn queue(&mut self, bytes: &[u8]) {
        self.pending.extend_from_slice(bytes);
    }

    /// Sends what is queued to the child.
    fn flush(&mut self) -> Result<()> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| failed("fast-import", "already finished".to_owned()))?;
        let sent = stdin.write_all(&self.pending).and_then(|()| stdin.flush());
        self.pending.clear();
        sent.map_err(|error| failed("fast-import", format!("write failed: {error}")))
    }

    /// Sends the queue once it is big enough that holding it is a cost.
    fn flush_if_large(&mut self) -> Result<()> {
        if self.pending.len() >= FLUSH_AT {
            self.flush()
        } else {
            Ok(())
        }
    }

    fn data(&mut self, bytes: &[u8]) {
        self.queue(format!("data {}\n", bytes.len()).as_bytes());
        self.queue(bytes);
        self.queue(b"\n");
    }

    fn op(&mut self, op: &Op<'_>) {
        match *op {
            Op::DeleteAll => self.queue(b"deleteall\n"),
            Op::Delete(path) => self.queue(format!("D {}\n", quote(path)).as_bytes()),
            Op::Modify {
                mode,
                content,
                path,
            } => match content {
                Content::Blob(mark) => {
                    self.queue(format!("M {mode} :{} {}\n", mark.0, quote(path)).as_bytes());
                }
                Content::Inline(bytes) => {
                    self.queue(format!("M {mode} inline {}\n", quote(path)).as_bytes());
                    self.data(bytes);
                }
            },
            Op::Note { commit, text } => {
                self.queue(format!("N inline {}\n", name(commit)).as_bytes());
                self.data(text);
            }
        }
    }

    /// What the child said on its way out, for an error message.
    fn stop_message(&mut self, fallback: &str) -> String {
        let mut stderr = String::new();
        if let Some(mut pipe) = self.child.stderr.take() {
            let _ = std::io::Read::read_to_string(&mut pipe, &mut stderr);
        }
        let stderr = stderr.lines().next().unwrap_or("").trim();
        if stderr.is_empty() {
            fallback.to_owned()
        } else {
            stderr.to_owned()
        }
    }

    fn delete_scratch(&mut self) {
        for reference in std::mem::take(&mut self.used) {
            let _ = git(&self.repo, &["update-ref", "-d", &reference]);
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        self.delete_scratch();
    }
}

/// How much is queued before it is sent without waiting for an id.
const FLUSH_AT: usize = 1 << 20;

/// How `fast-import` names a parent: a mark or a full id.
fn name(parent: &Parent) -> String {
    match parent {
        Parent::Commit(id) => id.clone(),
        Parent::Mark(mark) => format!(":{}", mark.0),
    }
}

/// A path as `fast-import` reads it: in double quotes, with `"`, `\`, control
/// characters, and non-ASCII bytes escaped, so no path can end a line or be
/// mistaken for syntax.
fn quote(path: &str) -> String {
    let mut out = String::with_capacity(path.len() + 2);
    out.push('"');
    for byte in path.bytes() {
        match byte {
            b'"' => out.push_str("\\\""),
            b'\\' => out.push_str("\\\\"),
            0x20..=0x7e => out.push(char::from(byte)),
            other => {
                out.push('\\');
                out.push(char::from(b'0' + (other >> 6)));
                out.push(char::from(b'0' + ((other >> 3) & 7)));
                out.push(char::from(b'0' + (other & 7)));
            }
        }
    }
    out.push('"');
    out
}

/// Creates a bare repository at `repo`, and its directory if it is missing.
///
/// # Errors
///
/// Returns [`crate::Error::GitFailed`] when `git` cannot run or refuses.
pub(crate) fn init_bare(repo: &Path) -> Result<()> {
    let output = std::process::Command::new(GIT)
        .args(["init", "--bare", "-q"])
        .arg(repo)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| failed("init", format!("cannot run git: {error}")))?;
    if output.status.success() {
        Ok(())
    } else {
        Err(failed(
            "init",
            String::from_utf8_lossy(&output.stderr).trim().to_owned(),
        ))
    }
}

/// Moves `name` to `new` only if it still holds `old` (`None` meaning it must
/// not exist yet): a compare-and-swap, so two writers cannot both succeed.
///
/// # Errors
///
/// Returns [`crate::Error::GitFailed`] when the reference no longer holds `old`.
pub(crate) fn update_ref(repo: &Path, name: &str, new: &str, old: Option<&str>) -> Result<()> {
    git(repo, &["update-ref", name, new, old.unwrap_or("")]).map(|_| ())
}

#[cfg(test)]
mod test;
