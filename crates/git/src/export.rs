//! Writing git history with `git fast-import` (ADR 0070, task 10.14).

use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};

use graftwood_core::FileMode;
use graftwood_store::GitOid;

use crate::GitError;

/// One file operation in an export commit.
#[derive(Clone, Debug)]
pub enum ExportChange<'a> {
    Modify {
        path: &'a str,
        mode: FileMode,
        content: &'a [u8],
    },
    Delete {
        path: &'a str,
    },
}

/// A long-lived `git fast-import` process.
pub struct FastImport {
    child: Option<Child>,
    stdin: Option<BufWriter<ChildStdin>>,
    marks_path: Option<PathBuf>,
}

impl FastImport {
    /// Start fast-import in the repository at `path`. Exported marks are
    /// written to a temporary file beside the repository.
    pub fn open(path: &Path, marks_path: &Path) -> Result<Self, GitError> {
        if let Some(parent) = marks_path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut child = Command::new("git")
            .arg("-C")
            .arg(path)
            .args([
                "fast-import",
                "--quiet",
                "--done",
                &format!("--export-marks={}", marks_path.display()),
            ])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| GitError::Protocol("git fast-import has no input".into()))?;
        let mut stream = Self {
            child: Some(child),
            stdin: Some(BufWriter::new(stdin)),
            marks_path: Some(marks_path.to_path_buf()),
        };
        stream.write(b"feature done\n")?;
        Ok(stream)
    }

    /// Add one commit to `branch`, `from` a parent (a mark such as `:3` or a
    /// raw object ID) or the empty tree, with any number of merge parents.
    #[allow(clippy::too_many_arguments)]
    pub fn commit(
        &mut self,
        mark: u64,
        branch: &str,
        from: Option<&str>,
        merges: &[String],
        author: &str,
        message: &str,
        timestamp: i64,
        changes: &[ExportChange<'_>],
    ) -> Result<(), GitError> {
        validate_branch(branch)?;
        let author = sanitize_author(author);
        let mut line = format!("commit refs/heads/{branch}\nmark :{mark}\n");
        line.push_str(&format!("author {author} {timestamp} +0000\n"));
        line.push_str(&format!("committer {author} {timestamp} +0000\n"));
        self.write(line.as_bytes())?;
        self.write_data(message.as_bytes())?;
        if let Some(from) = from {
            self.write(format!("from {from}\n").as_bytes())?;
        }
        for merge in merges {
            self.write(format!("merge {merge}\n").as_bytes())?;
        }
        for change in changes {
            match change {
                ExportChange::Modify {
                    path,
                    mode,
                    content,
                } => {
                    let mode = match mode {
                        FileMode::Regular => "100644",
                        FileMode::Executable => "100755",
                        FileMode::Symlink => "120000",
                    };
                    self.write(format!("M {mode} inline {}\n", path_token(path)).as_bytes())?;
                    self.write_data(content)?;
                }
                ExportChange::Delete { path } => {
                    self.write(format!("D {}\n", path_token(path)).as_bytes())?;
                }
            }
        }
        Ok(())
    }

    /// Point `branch` at an exported commit.
    pub fn reset(&mut self, branch: &str, mark: u64) -> Result<(), GitError> {
        validate_branch(branch)?;
        self.write(format!("reset refs/heads/{branch}\nfrom :{mark}\n").as_bytes())
    }

    /// Finish the stream and return the object ID exported for each mark.
    pub fn finish(mut self) -> Result<Vec<(u64, GitOid)>, GitError> {
        self.write(b"done\n")?;
        self.stdin.as_mut().expect("open").flush()?;
        drop(self.stdin.take());
        let output = self.child.take().expect("open").wait_with_output()?;
        if !output.status.success() {
            return Err(GitError::Git(format!(
                "git fast-import failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        let marks_path = self.marks_path.take().expect("open");
        let marks = std::fs::read_to_string(&marks_path)?;
        let _ = std::fs::remove_file(&marks_path);
        let mut out = Vec::new();
        for line in marks.lines() {
            let Some((mark, oid)) = line.split_once(' ') else {
                continue;
            };
            let mark = mark.strip_prefix(':').and_then(|m| m.parse::<u64>().ok());
            let oid = GitOid::from_hex(oid.trim());
            if let (Some(mark), Ok(oid)) = (mark, oid) {
                out.push((mark, oid));
            }
        }
        Ok(out)
    }

    fn write(&mut self, bytes: &[u8]) -> Result<(), GitError> {
        self.stdin.as_mut().expect("open").write_all(bytes)?;
        Ok(())
    }

    fn write_data(&mut self, bytes: &[u8]) -> Result<(), GitError> {
        let stdin = self.stdin.as_mut().expect("open");
        stdin.write_all(format!("data {}\n", bytes.len()).as_bytes())?;
        stdin.write_all(bytes)?;
        stdin.write_all(b"\n")?;
        Ok(())
    }
}

impl Drop for FastImport {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
        if let Some(path) = self.marks_path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

/// A git branch name this writer can put in a stream. It follows git's
/// check-ref-format rules closely enough to reject anything that would break
/// the stream or that git itself would reject.
fn validate_branch(branch: &str) -> Result<(), GitError> {
    let bad = branch.is_empty()
        || branch == "@"
        || branch.starts_with('/')
        || branch.ends_with('/')
        || branch.starts_with('.')
        || branch.ends_with('.')
        || branch.contains("..")
        || branch.contains("@{")
        || branch.contains("//")
        || branch.split('/').any(|part| {
            part.is_empty()
                || part.starts_with('.')
                || part.ends_with('.')
                || part.ends_with(".lock")
        })
        || branch.bytes().any(|byte| {
            byte < 0x20
                || byte == 0x7f
                || byte == b' '
                || matches!(byte, b'~' | b'^' | b':' | b'?' | b'*' | b'[' | b'\\')
        });
    if bad {
        Err(GitError::Unrepresentable {
            path: format!("branch {branch:?}"),
            reason: "not a valid git branch name".into(),
        })
    } else {
        Ok(())
    }
}

/// The author line of a commit: one line, no control characters, and never
/// empty (git rejects an empty identity).
fn sanitize_author(author: &str) -> String {
    let first = author.lines().next().unwrap_or("");
    let cleaned: String = first
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let cleaned = cleaned.trim();
    if cleaned.is_empty() {
        "unknown <unknown>".to_string()
    } else if !cleaned.contains('<') || !cleaned.contains('>') {
        format!("{cleaned} <unknown>")
    } else {
        cleaned.to_string()
    }
}

/// C-quote a path for fast-import when it contains anything the stream would
/// not take literally. Fast-import unquotes a path that starts with `"`.
fn path_token(path: &str) -> String {
    let needs_quote = path.starts_with('"')
        || path.bytes().any(|byte| {
            byte < 0x20 || byte == 0x7f || byte == b'"' || byte == b'\\' || byte >= 0x80
        });
    if !needs_quote {
        return path.to_string();
    }
    let mut out = String::from("\"");
    for byte in path.bytes() {
        match byte {
            b'\\' => out.push_str("\\\\"),
            b'"' => out.push_str("\\\""),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            b'\t' => out.push_str("\\t"),
            0x20..=0x7e => out.push(byte as char),
            other => out.push_str(&format!("\\{other:03o}")),
        }
    }
    out.push('"');
    out
}

#[cfg(test)]
mod tests {
    use std::path::Path;
    use std::process::Command;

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
            "git {args:?}: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).trim().to_string()
    }

    fn init() -> TempDir {
        let dir = tempfile::tempdir().unwrap();
        git(dir.path(), &["init", "-q", "-b", "main"]);
        git(dir.path(), &["config", "user.name", "Export"]);
        git(dir.path(), &["config", "user.email", "x@example.com"]);
        dir
    }

    #[test]
    fn merges_and_empty_commits_are_written() {
        let dir = init();
        let marks_path = dir.path().join("marks");
        let mut stream = FastImport::open(dir.path(), &marks_path).unwrap();
        stream
            .commit(
                1,
                "main",
                None,
                &[],
                "A <a@example.com>",
                "root\n",
                1,
                &[ExportChange::Modify {
                    path: "a",
                    mode: FileMode::Regular,
                    content: b"a\n",
                }],
            )
            .unwrap();
        stream
            .commit(
                2,
                "side",
                Some(":1"),
                &[],
                "A <a@example.com>",
                "side\n",
                2,
                &[ExportChange::Modify {
                    path: "s",
                    mode: FileMode::Regular,
                    content: b"s\n",
                }],
            )
            .unwrap();
        stream
            .commit(
                3,
                "main",
                Some(":1"),
                &[":2".to_string()],
                "A <a@example.com>",
                "merge\n",
                3,
                &[ExportChange::Modify {
                    path: "s",
                    mode: FileMode::Regular,
                    content: b"s\n",
                }],
            )
            .unwrap();
        stream
            .commit(
                4,
                "main",
                Some(":3"),
                &[],
                "A <a@example.com>",
                "empty\n",
                4,
                &[],
            )
            .unwrap();
        stream.reset("main", 4).unwrap();
        stream.finish().unwrap();

        assert_eq!(
            git(dir.path(), &["rev-list", "--count", "refs/heads/main"]),
            "4",
            "the empty commit is kept"
        );
        assert_eq!(git(dir.path(), &["show", "HEAD:s"]), "s");
        let merge = git(dir.path(), &["rev-parse", "HEAD^"]);
        assert_eq!(
            git(dir.path(), &["rev-parse", &format!("{merge}^2")]).len(),
            40,
            "the merge has its second parent"
        );
    }

    #[test]
    fn the_same_commit_exported_twice_has_the_same_object_id() {
        let mut ids = Vec::new();
        for _ in 0..2 {
            let dir = init();
            let marks_path = dir.path().join("marks");
            let mut stream = FastImport::open(dir.path(), &marks_path).unwrap();
            stream
                .commit(
                    1,
                    "main",
                    None,
                    &[],
                    "A <a@example.com>",
                    "root\n",
                    1_700_000_000,
                    &[ExportChange::Modify {
                        path: "a",
                        mode: FileMode::Regular,
                        content: b"a\n",
                    }],
                )
                .unwrap();
            stream.reset("main", 1).unwrap();
            let marks = stream.finish().unwrap();
            ids.push(marks[0].1);
        }
        assert_eq!(ids[0], ids[1], "author, committer and time are fixed");
    }

    #[test]
    fn commits_trees_parents_and_modes() {
        let dir = init();
        let marks = dir.path().join("marks");
        let mut stream = FastImport::open(dir.path(), &marks).unwrap();
        stream
            .commit(
                1,
                "main",
                None,
                &[],
                "A <a@example.com>",
                "root\n",
                1_700_000_000,
                &[
                    ExportChange::Modify {
                        path: "a.txt",
                        mode: FileMode::Regular,
                        content: b"one\n",
                    },
                    ExportChange::Modify {
                        path: "run.sh",
                        mode: FileMode::Executable,
                        content: b"echo\n",
                    },
                    ExportChange::Modify {
                        path: "link",
                        mode: FileMode::Symlink,
                        content: b"a.txt",
                    },
                ],
            )
            .unwrap();
        stream
            .commit(
                2,
                "main",
                Some(":1"),
                &[],
                "B <b@example.com>",
                "second\n",
                1_700_000_100,
                &[
                    ExportChange::Modify {
                        path: "a.txt",
                        mode: FileMode::Regular,
                        content: b"two\n",
                    },
                    ExportChange::Delete { path: "link" },
                ],
            )
            .unwrap();
        stream.reset("main", 2).unwrap();
        let marks = stream.finish().unwrap();
        assert_eq!(marks.len(), 2);

        assert_eq!(git(dir.path(), &["rev-parse", "refs/heads/main"]).len(), 40);
        assert_eq!(git(dir.path(), &["show", "HEAD:a.txt"]), "two");
        let run = git(dir.path(), &["ls-tree", "HEAD", "run.sh"]);
        assert!(run.starts_with("100755 blob "), "{run}");
        assert!(run.ends_with("\trun.sh"), "{run}");
        assert!(
            git(dir.path(), &["ls-tree", "--name-only", "HEAD"])
                .lines()
                .all(|l| l != "link")
        );
        assert_eq!(git(dir.path(), &["rev-list", "--count", "HEAD"]), "2");
        assert_eq!(git(dir.path(), &["rev-parse", "HEAD^"]).len(), 40);
    }
    #[test]
    fn hostile_paths_authors_and_branches_are_handled() {
        let dir = init();
        let marks = dir.path().join("marks");
        let mut stream = FastImport::open(dir.path(), &marks).unwrap();
        stream
            .commit(
                1,
                "main",
                None,
                &[],
                "A <a@example.com>\nM 100644 inline evil\n#",
                "root\n",
                1,
                &[
                    ExportChange::Modify {
                        path: "a\nb",
                        mode: FileMode::Regular,
                        content: b"newline\n",
                    },
                    ExportChange::Modify {
                        path: "\"q\"",
                        mode: FileMode::Regular,
                        content: b"quote\n",
                    },
                    ExportChange::Modify {
                        path: "unicodé.txt",
                        mode: FileMode::Regular,
                        content: b"unicode\n",
                    },
                    ExportChange::Modify {
                        path: "with space",
                        mode: FileMode::Regular,
                        content: b"space\n",
                    },
                ],
            )
            .unwrap();
        stream
            .commit(
                2,
                "main",
                Some(":1"),
                &[],
                "",
                "empty author\n",
                2,
                &[ExportChange::Modify {
                    path: "c",
                    mode: FileMode::Regular,
                    content: b"c\n",
                }],
            )
            .unwrap();
        stream.reset("main", 2).unwrap();
        stream.finish().unwrap();

        let names = Command::new("git")
            .arg("-C")
            .arg(dir.path())
            .args(["ls-tree", "-r", "-z", "--name-only", "HEAD"])
            .output()
            .unwrap();
        assert!(names.status.success());
        let names: Vec<String> = String::from_utf8_lossy(&names.stdout)
            .split('\0')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect();
        for expected in ["a\nb", "\"q\"", "unicodé.txt", "with space", "c"] {
            assert!(names.iter().any(|n| n == expected), "{expected}: {names:?}");
        }
        assert_eq!(
            git(dir.path(), &["show", "-s", "--format=%an <%ae>", "HEAD^"]),
            "A <a@example.com>"
        );
        assert_eq!(
            git(dir.path(), &["show", "-s", "--format=%an <%ae>", "HEAD"]),
            "unknown <unknown>"
        );

        let mut bad = FastImport::open(dir.path(), &dir.path().join("bad.marks")).unwrap();
        let err = bad
            .commit(
                1,
                "release/a b",
                None,
                &[],
                "A <a@example.com>",
                "m\n",
                1,
                &[],
            )
            .unwrap_err();
        assert!(matches!(err, GitError::Unrepresentable { .. }), "{err}");
    }
}
