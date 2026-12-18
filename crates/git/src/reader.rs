//! Reading git commits in topological order (ADR 0070).

use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, Stdio};

use graftwood_store::GitOid;

use crate::GitError;

/// A git repository opened for reading.
#[derive(Debug)]
pub struct GitRepository {
    path: PathBuf,
}

impl GitRepository {
    /// Open the repository at `path`, checking that git accepts it.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, GitError> {
        let path = path.into();
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(&path).args(["rev-parse", "--git-dir"]);
        let output = cmd.output()?;
        if !output.status.success() {
            let message = String::from_utf8_lossy(&output.stderr);
            return Err(GitError::Git(format!(
                "{} is not a git repository: {}",
                path.display(),
                message.trim()
            )));
        }
        Ok(Self { path })
    }

    /// The path this repository was opened at.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Whether this repository has the commit object.
    pub fn has_commit(&self, oid: &GitOid) -> bool {
        std::process::Command::new("git")
            .arg("-C")
            .arg(&self.path)
            .args(["cat-file", "-e", &format!("{oid}^{{commit}}")])
            .status()
            .is_ok_and(|status| status.success())
    }

    /// Read one commit by object ID.
    pub fn commit(&self, oid: &GitOid) -> Result<Commit, GitError> {
        CatFile::open(&self.path)?.read_commit(oid)
    }

    /// Commits reachable from `tips` that are not ancestors of `stop`, oldest
    /// first.
    ///
    /// The order is git's topological order, so a parent always comes before
    /// its children. Reading is streaming: only the commit object being parsed
    /// and the pending list are held in memory.
    pub fn commits(&self, tips: &[GitOid], stop: &[GitOid]) -> Result<Commits, GitError> {
        if tips.is_empty() {
            return Err(GitError::Git("no tips to read".into()));
        }
        let mut cmd = Command::new("git");
        cmd.arg("-C")
            .arg(&self.path)
            .args(["rev-list", "--topo-order", "--reverse"]);
        for tip in tips {
            cmd.arg(tip.to_hex());
        }
        if !stop.is_empty() {
            cmd.arg("--not");
            for oid in stop {
                cmd.arg(oid.to_hex());
            }
        }
        cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        let mut child = cmd.spawn()?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| GitError::Protocol("git rev-list has no output".into()))?;
        let cat = CatFile::open(&self.path)?;
        Ok(Commits {
            rev: BufReader::new(stdout),
            child,
            cat,
            finished: false,
        })
    }
}

/// A commit read from git, before it is translated into a changeset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Commit {
    /// The commit's object ID.
    pub oid: GitOid,
    /// The tree the commit names.
    pub tree: GitOid,
    /// Parents in git's order; the first is the diff base (ADR 0067).
    pub parents: Vec<GitOid>,
    /// The author field without the trailing time: `Name <email>`, as bytes.
    pub author: Vec<u8>,
    /// The author time in seconds since the Unix epoch.
    pub author_time: i64,
    /// The commit message, as bytes, trailing newline included.
    pub message: Vec<u8>,
}

impl Commit {
    fn parse(oid: GitOid, content: Vec<u8>) -> Result<Self, GitError> {
        let (headers, message) = match content.windows(2).position(|w| w == b"\n\n") {
            Some(index) => (&content[..index], content[index + 2..].to_vec()),
            None => (&content[..], Vec::new()),
        };
        let mut tree = None;
        let mut parents = Vec::new();
        let mut author = None;
        let mut author_time = None;
        for line in headers.split(|byte| *byte == b'\n') {
            if let Some(rest) = line.strip_prefix(b"tree ") {
                tree = Some(parse_oid(rest)?);
            } else if let Some(rest) = line.strip_prefix(b"parent ") {
                parents.push(parse_oid(rest)?);
            } else if let Some(rest) = line.strip_prefix(b"author ") {
                let (who, timestamp) = parse_author(rest)?;
                author = Some(who);
                author_time = Some(timestamp);
            }
        }
        Ok(Self {
            oid,
            tree: tree.ok_or_else(|| GitError::Protocol("commit has no tree".into()))?,
            parents,
            author: author.ok_or_else(|| GitError::Protocol("commit has no author".into()))?,
            author_time: author_time
                .ok_or_else(|| GitError::Protocol("commit has no author time".into()))?,
            message,
        })
    }
}

fn parse_oid(bytes: &[u8]) -> Result<GitOid, GitError> {
    let text = std::str::from_utf8(bytes)
        .map_err(|_| GitError::Protocol("object ID is not ASCII".into()))?;
    GitOid::from_hex(text.trim()).map_err(|err| GitError::Protocol(err.to_string()))
}

/// Split `Name <email> 1700000000 +0100` into the identity and the timestamp.
fn parse_author(bytes: &[u8]) -> Result<(Vec<u8>, i64), GitError> {
    let (rest, _timezone) = rsplit_space(bytes)
        .ok_or_else(|| GitError::Protocol("author line has no timezone".into()))?;
    let (who, timestamp) = rsplit_space(rest)
        .ok_or_else(|| GitError::Protocol("author line has no timestamp".into()))?;
    let timestamp = std::str::from_utf8(timestamp)
        .map_err(|_| GitError::Protocol("author time is not ASCII".into()))?
        .parse::<i64>()
        .map_err(|_| GitError::Protocol("author time is not a number".into()))?;
    Ok((who.to_vec(), timestamp))
}

fn rsplit_space(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let index = bytes.iter().rposition(|byte| *byte == b' ')?;
    Some((&bytes[..index], &bytes[index + 1..]))
}

/// The stream of commits from `GitRepository::commits`.
pub struct Commits {
    rev: BufReader<ChildStdout>,
    child: Child,
    cat: CatFile,
    finished: bool,
}

impl Iterator for Commits {
    type Item = Result<Commit, GitError>;

    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.finished {
                return None;
            }
            let mut line = String::new();
            match self.rev.read_line(&mut line) {
                Ok(0) => {
                    self.finished = true;
                    return self.finish();
                }
                Ok(_) if line.trim().is_empty() => continue,
                Ok(_) => {
                    let oid = match GitOid::from_hex(line.trim()) {
                        Ok(oid) => oid,
                        Err(err) => {
                            self.finished = true;
                            return Some(Err(GitError::Protocol(err.to_string())));
                        }
                    };
                    return Some(self.cat.read_commit(&oid));
                }
                Err(err) => {
                    self.finished = true;
                    return Some(Err(err.into()));
                }
            }
        }
    }
}

impl Commits {
    fn finish(&mut self) -> Option<Result<Commit, GitError>> {
        let mut stderr = String::new();
        if let Some(mut pipe) = self.child.stderr.take() {
            let _ = pipe.read_to_string(&mut stderr);
        }
        match self.child.wait() {
            Ok(status) if status.success() => None,
            Ok(status) => Some(Err(GitError::Git(format!(
                "git rev-list exited with {status}: {}",
                stderr.trim()
            )))),
            Err(err) => Some(Err(err.into())),
        }
    }
}

impl Drop for Commits {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// A long-lived `git cat-file --batch` process.
pub(crate) struct CatFile {
    child: Child,
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
}

impl CatFile {
    pub(crate) fn open(path: &Path) -> Result<Self, GitError> {
        let mut child = Command::new("git")
            .arg("-C")
            .arg(path)
            .args(["cat-file", "--batch"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| GitError::Protocol("git cat-file has no input".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| GitError::Protocol("git cat-file has no output".into()))?;
        Ok(Self {
            child,
            stdin,
            stdout: BufReader::new(stdout),
        })
    }

    pub(crate) fn read_commit(&mut self, oid: &GitOid) -> Result<Commit, GitError> {
        let content = self.read_object(oid, "commit", u64::MAX)?;
        Commit::parse(*oid, content)
    }

    pub(crate) fn read_blob(&mut self, oid: &GitOid, limit: u64) -> Result<Vec<u8>, GitError> {
        self.read_object(oid, "blob", limit)
    }

    fn read_object(
        &mut self,
        oid: &GitOid,
        expected: &str,
        limit: u64,
    ) -> Result<Vec<u8>, GitError> {
        writeln!(self.stdin, "{oid}")?;
        self.stdin.flush()?;

        let mut header = String::new();
        if self.stdout.read_line(&mut header)? == 0 {
            return Err(GitError::Protocol("git cat-file ended early".into()));
        }
        let fields: Vec<&str> = header.trim_end().split(' ').collect();
        if fields.len() == 2 && fields[1] == "missing" {
            return Err(GitError::Git(format!("object {oid} is missing")));
        }
        if fields.len() != 3 || fields[1] != expected {
            return Err(GitError::Protocol(format!(
                "expected a {expected} for {oid}, got {:?}",
                header.trim_end()
            )));
        }
        let size: u64 = fields[2]
            .parse()
            .map_err(|_| GitError::Protocol(format!("bad object size {:?}", fields[2])))?;
        if size > limit {
            // Keep the batch stream aligned before reporting the refusal, so
            // the next lookup still works.
            self.discard(size)?;
            return Err(GitError::BlobTooLarge {
                oid: *oid,
                size,
                limit,
            });
        }
        let size = usize::try_from(size).map_err(|_| {
            GitError::Protocol("object is larger than this machine can hold".into())
        })?;
        let mut content = vec![0u8; size];
        self.stdout.read_exact(&mut content)?;
        self.read_newline()?;
        Ok(content)
    }

    fn discard(&mut self, size: u64) -> Result<(), GitError> {
        let mut buffer = [0u8; 8192];
        let mut left = size;
        while left > 0 {
            let chunk = usize::try_from(left.min(buffer.len() as u64)).unwrap_or(buffer.len());
            self.stdout.read_exact(&mut buffer[..chunk])?;
            left -= chunk as u64;
        }
        self.read_newline()
    }

    fn read_newline(&mut self) -> Result<(), GitError> {
        let mut newline = [0u8; 1];
        self.stdout.read_exact(&mut newline)?;
        if newline[0] != b'\n' {
            return Err(GitError::Protocol(
                "git cat-file did not end the object with a newline".into(),
            ));
        }
        Ok(())
    }
}

impl Drop for CatFile {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use tempfile::TempDir;

    use super::*;

    fn git(dir: &Path, args: &[&str]) -> String {
        let output = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(args)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .expect("run git");
        assert!(
            output.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn init() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        git(dir.path(), &["config", "user.name", "Importer Test"]);
        git(dir.path(), &["config", "user.email", "import@example.com"]);
        git(dir.path(), &["config", "commit.gpgsign", "false"]);
        dir
    }

    fn write(dir: &Path, name: &str, content: &str) {
        fs::write(dir.join(name), content).unwrap();
    }

    fn commit(dir: &Path, message: &str) -> GitOid {
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", message]);
        GitOid::from_hex(&git(dir, &["rev-parse", "HEAD"])).unwrap()
    }

    fn collect(repo: &GitRepository, tips: &[GitOid], stop: &[GitOid]) -> Vec<Commit> {
        repo.commits(tips, stop)
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    #[test]
    fn commits_come_parents_first_with_their_metadata() {
        let dir = init();
        write(dir.path(), "a.txt", "one\n");
        let root = commit(dir.path(), "root");

        write(dir.path(), "b.txt", "two\n");
        let second = commit(dir.path(), "second");

        let repo = GitRepository::open(dir.path()).unwrap();
        let commits = collect(&repo, &[second], &[]);
        assert_eq!(
            commits.iter().map(|c| c.oid).collect::<Vec<_>>(),
            vec![root, second]
        );
        assert_eq!(commits[0].parents, vec![]);
        assert_eq!(commits[1].parents, vec![root]);
        assert_eq!(commits[1].author, b"Importer Test <import@example.com>");
        assert!(commits[1].author_time > 0);
        assert_eq!(commits[1].message, b"second\n");
        assert_ne!(commits[1].tree, commits[0].tree);
    }

    #[test]
    fn merge_commits_keep_every_parent_in_order() {
        let dir = init();
        write(dir.path(), "a.txt", "one\n");
        let root = commit(dir.path(), "root");
        write(dir.path(), "b.txt", "two\n");
        let main = commit(dir.path(), "main");

        git(
            dir.path(),
            &["checkout", "-q", "-b", "side", &root.to_hex()],
        );
        write(dir.path(), "c.txt", "three\n");
        let side = commit(dir.path(), "side");
        git(dir.path(), &["checkout", "-q", "main"]);
        git(
            dir.path(),
            &["merge", "-q", "--no-ff", "side", "-m", "merge"],
        );
        let merge = GitOid::from_hex(&git(dir.path(), &["rev-parse", "HEAD"])).unwrap();

        let repo = GitRepository::open(dir.path()).unwrap();
        let commits = collect(&repo, &[merge], &[]);
        assert_eq!(commits.last().unwrap().oid, merge);
        assert_eq!(commits.last().unwrap().parents, vec![main, side]);
        let position = |oid: GitOid| commits.iter().position(|c| c.oid == oid).unwrap();
        for commit in &commits {
            for parent in &commit.parents {
                assert!(position(*parent) < position(commit.oid));
            }
        }
    }

    #[test]
    fn stop_excludes_mapped_commits_and_their_ancestors() {
        let dir = init();
        write(dir.path(), "a.txt", "one\n");
        let root = commit(dir.path(), "root");
        write(dir.path(), "b.txt", "two\n");
        let second = commit(dir.path(), "second");
        git(
            dir.path(),
            &["checkout", "-q", "-b", "side", &root.to_hex()],
        );
        write(dir.path(), "c.txt", "three\n");
        let side = commit(dir.path(), "side");

        let repo = GitRepository::open(dir.path()).unwrap();
        let commits = collect(&repo, &[side], &[second]);
        assert_eq!(
            commits.iter().map(|c| c.oid).collect::<Vec<_>>(),
            vec![side]
        );
    }

    #[test]
    fn a_path_that_is_not_a_repository_is_named() {
        let dir = tempfile::tempdir().unwrap();
        let err = GitRepository::open(dir.path()).unwrap_err();
        assert!(err.to_string().contains("not a git repository"), "{err}");
    }

    #[test]
    fn sha256_repositories_are_read_when_git_supports_them() {
        let dir = tempfile::tempdir().unwrap();
        let init = Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["init", "-q", "--object-format=sha256"])
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .output()
            .unwrap();
        if !init.status.success() {
            return;
        }
        git(dir.path(), &["config", "user.name", "Importer Test"]);
        git(dir.path(), &["config", "user.email", "import@example.com"]);
        write(dir.path(), "a.txt", "one\n");
        let head = commit(dir.path(), "root");
        assert_eq!(head.len(), 32);

        let repo = GitRepository::open(dir.path()).unwrap();
        let commits = collect(&repo, &[head], &[]);
        assert_eq!(commits.len(), 1);
        assert_eq!(commits[0].oid, head);
    }
}
