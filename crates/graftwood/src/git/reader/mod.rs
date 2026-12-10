//! The two `git` children that read a repository.
//!
//! [`Reader::open`] checks that a path is a git repository and starts `git
//! cat-file --batch`, which then answers any number of [`Reader::object`]
//! requests over one pipe. Commit chains and branch names come from short
//! `git` runs. Nothing here writes to the repository.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use crate::{Error, Result};

/// What kind of object git holds under an id.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Kind {
    /// File contents.
    Blob,
    /// A directory listing.
    Tree,
    /// A commit.
    Commit,
    /// An annotated tag.
    Tag,
}

/// An object read from the repository.
#[derive(Debug)]
pub(crate) struct Object {
    /// The kind of object.
    pub(crate) kind: Kind,
    /// Its contents, without git's framing header.
    pub(crate) bytes: Vec<u8>,
}

/// What asking for an object by id found.
#[derive(Debug)]
pub(crate) enum Fetched {
    /// The repository does not hold it.
    Missing,
    /// It is larger than the limit given, and was not kept.
    TooLarge,
    /// The object.
    Found(Object),
}

/// A running `git cat-file --batch` on one repository.
#[derive(Debug)]
pub(crate) struct Reader {
    repo: PathBuf,
    child: Child,
    stdin: Option<ChildStdin>,
    stdout: BufReader<ChildStdout>,
    width: usize,
}

impl Reader {
    /// Opens the repository at `repo`, a git directory or a working tree.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GitFailed`] when `git` cannot run, `repo` is not a
    /// repository, or its object format is not one this reader knows.
    pub(crate) fn open(repo: &Path) -> Result<Self> {
        Self::open_with(GIT, repo)
    }

    /// [`Reader::open`] running `program` as `git`.
    fn open_with(program: &str, repo: &Path) -> Result<Self> {
        git_with(program, repo, &["rev-parse", "--git-dir"])?;
        let format = git_with(program, repo, &["rev-parse", "--show-object-format"])?;
        let width = id_width(format.trim())?;
        let mut child = command(program, repo, &["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|error| failed("cat-file --batch", error.to_string()))?;
        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .map(BufReader::new)
            .ok_or_else(|| failed("cat-file --batch", "no output pipe".to_owned()))?;
        Ok(Self {
            repo: repo.to_path_buf(),
            child,
            stdin,
            stdout,
            width,
        })
    }

    /// The width in bytes of this repository's object ids: 20 for SHA-1, 32
    /// for SHA-256.
    pub(crate) fn id_width(&self) -> usize {
        self.width
    }

    /// The name of the branch `HEAD` is on.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GitFailed`] when `HEAD` is detached.
    pub(crate) fn current_branch(&self) -> Result<String> {
        git(&self.repo, &["symbolic-ref", "--short", "-q", "HEAD"])
            .map(|name| name.trim().to_owned())
            .map_err(|_| {
                failed(
                    "symbolic-ref HEAD",
                    "HEAD is not on a branch; name one with --branch".to_owned(),
                )
            })
    }

    /// The commit id that `branch` names, or that `HEAD` names when `branch`
    /// is `None`.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GitFailed`] when the name does not resolve to a
    /// commit.
    pub(crate) fn resolve(&self, branch: Option<&str>) -> Result<String> {
        let spec = format!("{}^{{commit}}", branch.unwrap_or("HEAD"));
        let out = git(
            &self.repo,
            &["rev-parse", "--verify", "--end-of-options", &spec],
        )?;
        Ok(out.trim().to_owned())
    }

    /// The commits on `tip`'s first-parent chain, oldest first, leaving out
    /// `after` and everything before it when it is given.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GitFailed`] when either id is unknown.
    pub(crate) fn first_parents(&self, tip: &str, after: Option<&str>) -> Result<Vec<String>> {
        let range = after.map_or_else(|| tip.to_owned(), |after| format!("{after}..{tip}"));
        let out = git(
            &self.repo,
            &[
                "rev-list",
                "--first-parent",
                "--reverse",
                "--end-of-options",
                &range,
            ],
        )?;
        Ok(out.lines().map(str::to_owned).collect())
    }

    /// Whether commit `ancestor` is `descendant` or one of its ancestors.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GitFailed`] when either commit is unknown.
    pub(crate) fn is_ancestor(&self, ancestor: &str, descendant: &str) -> Result<bool> {
        let args = ["merge-base", "--is-ancestor", ancestor, descendant];
        let output = command(GIT, &self.repo, &args)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| {
                failed(
                    "merge-base --is-ancestor",
                    format!("cannot run git: {error}"),
                )
            })?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(failed(
                "merge-base --is-ancestor",
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            )),
        }
    }

    /// The commit id that the reference `name` holds, or `None` when it does
    /// not exist.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GitFailed`] when `git` cannot run.
    pub(crate) fn ref_value(&self, name: &str) -> Result<Option<String>> {
        let args = ["rev-parse", "--verify", "-q", "--end-of-options", name];
        Ok(self
            .answer("rev-parse", &args)?
            .map(|out| String::from_utf8_lossy(&out).trim().to_owned()))
    }

    /// The note that the notes reference `notes_ref` holds for `commit`, or
    /// `None` when there is none, including when the reference does not exist.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GitFailed`] when `git` cannot run or the note is not
    /// UTF-8.
    pub(crate) fn note(&self, notes_ref: &str, commit: &str) -> Result<Option<String>> {
        let reference = format!("--ref={notes_ref}");
        let args = ["notes", reference.as_str(), "show", commit];
        self.answer("notes show", &args)?
            .map(|out| {
                String::from_utf8(out)
                    .map_err(|_| failed("notes show", "the note is not UTF-8".to_owned()))
            })
            .transpose()
    }

    /// The commits that carry a note in `notes_ref`, from one `git notes list`; empty when the
    /// reference does not exist.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GitFailed`] when `git` cannot run.
    pub(crate) fn annotated(&self, notes_ref: &str) -> Result<std::collections::HashSet<String>> {
        if self.ref_value(notes_ref)?.is_none() {
            return Ok(std::collections::HashSet::new());
        }
        let reference = format!("--ref={notes_ref}");
        let args = ["notes", reference.as_str(), "list"];
        let listing = self.answer("notes list", &args)?.unwrap_or_default();
        Ok(String::from_utf8_lossy(&listing)
            .lines()
            .filter_map(|line| line.split_whitespace().nth(1))
            .map(str::to_owned)
            .collect())
    }

    /// Runs a `git` command whose exit code 1 means "nothing there": its
    /// output on success, `None` on code 1, and an error on anything else.
    fn answer(&self, name: &str, args: &[&str]) -> Result<Option<Vec<u8>>> {
        let output = command(GIT, &self.repo, args)
            .stdin(Stdio::null())
            .output()
            .map_err(|error| failed(name, format!("cannot run git: {error}")))?;
        match output.status.code() {
            Some(0) => Ok(Some(output.stdout)),
            Some(1) => Ok(None),
            _ => Err(failed(
                name,
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            )),
        }
    }

    /// Reads the object with this hex id, or `None` when the repository does
    /// not hold it.
    ///
    /// # Errors
    ///
    /// Returns [`Error::GitFailed`] when `git` stops answering or answers
    /// something that is not a `cat-file --batch` header.
    pub(crate) fn object(&mut self, id: &str) -> Result<Option<Object>> {
        // With no limit, an object is never too large.
        Ok(match self.fetch(id, usize::MAX)? {
            Fetched::Found(object) => Some(object),
            Fetched::Missing | Fetched::TooLarge => None,
        })
    }

    /// Reads the object with this hex id unless it is larger than `limit`
    /// bytes, in which case its body is read past and discarded, so a huge
    /// blob is never held in memory.
    ///
    /// # Errors
    ///
    /// As for [`Reader::object`].
    pub(crate) fn fetch(&mut self, id: &str, limit: usize) -> Result<Fetched> {
        let stdin = self
            .stdin
            .as_mut()
            .ok_or_else(|| failed("cat-file --batch", "already closed".to_owned()))?;
        stdin
            .write_all(id.as_bytes())
            .and_then(|()| stdin.write_all(b"\n"))
            .and_then(|()| stdin.flush())
            .map_err(|error| failed("cat-file --batch", format!("write failed: {error}")))?;
        read_object(&mut self.stdout, limit)
    }
}

/// Reads one `cat-file --batch` answer: a header line, then the object's
/// bytes and a newline, or a `missing` line.
fn read_object(from: &mut impl BufRead, limit: usize) -> Result<Fetched> {
    let io = |error: std::io::Error| failed("cat-file --batch", format!("read failed: {error}"));
    let mut header = String::new();
    if from.read_line(&mut header).map_err(io)? == 0 {
        return Err(failed("cat-file --batch", "ended unexpectedly".to_owned()));
    }
    let header = header.trim_end();
    if header.ends_with(" missing") {
        return Ok(Fetched::Missing);
    }
    let mut fields = header.rsplitn(3, ' ');
    let (size, kind) = (fields.next(), fields.next());
    let (Some(size), Some(kind)) = (size, kind) else {
        return Err(failed(
            "cat-file --batch",
            format!("unexpected answer {header}"),
        ));
    };
    let kind = match kind {
        "blob" => Kind::Blob,
        "tree" => Kind::Tree,
        "commit" => Kind::Commit,
        "tag" => Kind::Tag,
        other => return Err(failed("cat-file --batch", format!("unknown kind {other}"))),
    };
    let size: usize = size
        .parse()
        .map_err(|_| failed("cat-file --batch", format!("bad size {size}")))?;
    if size > limit {
        // Body and trailing newline, read and thrown away.
        let wanted = size as u64 + 1;
        let skipped = std::io::copy(&mut from.take(wanted), &mut std::io::sink()).map_err(io)?;
        if skipped != wanted {
            return Err(failed("cat-file --batch", "ended unexpectedly".to_owned()));
        }
        return Ok(Fetched::TooLarge);
    }
    let mut bytes = vec![0; size];
    from.read_exact(&mut bytes).map_err(io)?;
    let mut newline = [0; 1];
    from.read_exact(&mut newline).map_err(io)?;
    Ok(Fetched::Found(Object { kind, bytes }))
}

impl Drop for Reader {
    fn drop(&mut self) {
        drop(self.stdin.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The program that is run as `git`.
pub(super) const GIT: &str = "git";

/// The width in bytes of ids in a repository whose object format is `format`.
fn id_width(format: &str) -> Result<usize> {
    match format {
        "sha1" => Ok(20),
        "sha256" => Ok(32),
        other => Err(failed(
            "rev-parse --show-object-format",
            format!("unknown object format {other}"),
        )),
    }
}

/// A `git -C repo ...` command that reads and never takes an optional lock.
pub(super) fn command(program: &str, repo: &Path, args: &[&str]) -> Command {
    let mut command = Command::new(program);
    command
        .arg("-C")
        .arg(repo)
        .args(args)
        .env("GIT_OPTIONAL_LOCKS", "0");
    command
}

/// Runs a `git` command to completion and returns what it printed.
pub(super) fn git(repo: &Path, args: &[&str]) -> Result<String> {
    git_with(GIT, repo, args)
}

/// [`git`] running `program` as `git`.
fn git_with(program: &str, repo: &Path, args: &[&str]) -> Result<String> {
    let name = args.join(" ");
    let output = command(program, repo, args)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| failed(&name, format!("cannot run git: {error}")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(failed(&name, stderr.trim().to_owned()));
    }
    String::from_utf8(output.stdout).map_err(|_| failed(&name, "output is not UTF-8".to_owned()))
}

pub(super) fn failed(command: &str, message: String) -> Error {
    Error::GitFailed {
        command: command.to_owned(),
        message,
    }
}

#[cfg(test)]
mod test;
