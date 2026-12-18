//! Reading a commit's tree and blame for import verification (task 10.12).

use std::process::Command;

use graftwood_store::GitOid;

use crate::GitError;
use crate::reader::{Commit, GitRepository};

/// One entry in a git tree, as git stores it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RawTreeEntry {
    pub path: Vec<u8>,
    pub mode: u32,
    pub blob: GitOid,
}

impl GitRepository {
    /// Every blob and gitlink in a commit's tree, recursively, in path order.
    pub fn raw_tree(&self, commit: &Commit) -> Result<Vec<RawTreeEntry>, GitError> {
        let output = Command::new("git")
            .arg("-C")
            .arg(self.path())
            .args(["ls-tree", "-r", "-z", &commit.oid.to_hex()])
            .output()?;
        if !output.status.success() {
            return Err(GitError::Git(format!(
                "git ls-tree failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        let mut entries = Vec::new();
        for record in output.stdout.split(|byte| *byte == 0) {
            if record.is_empty() {
                continue;
            }
            let tab = record
                .iter()
                .position(|byte| *byte == b'\t')
                .ok_or_else(|| GitError::Protocol("a tree entry has no path".into()))?;
            let (header, path) = (&record[..tab], &record[tab + 1..]);
            let header = std::str::from_utf8(header)
                .map_err(|_| GitError::Protocol("a tree header is not ASCII".into()))?;
            let fields: Vec<&str> = header.split(' ').collect();
            if fields.len() != 3 {
                return Err(GitError::Protocol(format!(
                    "a tree header has {} fields: {header:?}",
                    fields.len()
                )));
            }
            let mode = u32::from_str_radix(fields[0], 8)
                .map_err(|_| GitError::Protocol(format!("bad tree mode {:?}", fields[0])))?;
            let blob =
                GitOid::from_hex(fields[2]).map_err(|err| GitError::Protocol(err.to_string()))?;
            entries.push(RawTreeEntry {
                path: path.to_vec(),
                mode,
                blob,
            });
        }
        Ok(entries)
    }

    /// The commit and origin line (counted from 0) that `git blame` attributes
    /// each line of `path` at `commit` to, in file order, using `--no-follow`
    /// so renames are not followed (the import does not record renames; task
    /// 10.12).
    pub fn blame_lines(&self, commit: &Commit, path: &str) -> Result<Vec<(GitOid, u32)>, GitError> {
        let output = Command::new("git")
            .arg("-C")
            .arg(self.path())
            .args([
                "blame",
                "--line-porcelain",
                "--no-follow",
                &commit.oid.to_hex(),
                "--",
                path,
            ])
            .output()?;
        if !output.status.success() {
            return Err(GitError::Git(format!(
                "git blame failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        let text = String::from_utf8_lossy(&output.stdout);
        let mut lines: Vec<(u32, GitOid, u32)> = Vec::new();
        for line in text.lines() {
            let Some((first, rest)) = line.split_once(' ') else {
                continue;
            };
            if first.len() != 40 && first.len() != 64 {
                continue;
            }
            let Ok(oid) = GitOid::from_hex(first) else {
                continue;
            };
            let mut fields = rest.split(' ');
            let (orig_line, final_line, count) = match (
                fields.next().and_then(|v| v.parse::<u32>().ok()),
                fields.next().and_then(|v| v.parse::<u32>().ok()),
                fields.next().and_then(|v| v.parse::<u32>().ok()),
            ) {
                (Some(orig), Some(final_line), Some(count)) => (orig, final_line, count),
                _ => continue,
            };
            for offset in 0..count {
                lines.push((
                    final_line.saturating_add(offset),
                    oid,
                    orig_line.saturating_sub(1).saturating_add(offset),
                ));
            }
        }
        lines.sort_by_key(|(final_line, _, _)| *final_line);
        Ok(lines
            .into_iter()
            .map(|(_, oid, origin_line)| (oid, origin_line))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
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
        git(dir.path(), &["config", "user.name", "Verify"]);
        git(dir.path(), &["config", "user.email", "v@example.com"]);
        git(dir.path(), &["config", "commit.gpgsign", "false"]);
        dir
    }

    fn head(dir: &Path) -> Commit {
        let oid = GitOid::from_hex(&git(dir, &["rev-parse", "HEAD"])).unwrap();
        GitRepository::open(dir).unwrap().commit(&oid).unwrap()
    }

    #[test]
    fn the_tree_lists_every_blob_with_its_mode() {
        let dir = init();
        fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        fs::write(dir.path().join("run.sh"), "echo\n").unwrap();
        fs::set_permissions(
            dir.path().join("run.sh"),
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        std::os::unix::fs::symlink("a.txt", dir.path().join("link")).unwrap();
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-q", "-m", "root"]);
        let repo = GitRepository::open(dir.path()).unwrap();
        let tree = repo.raw_tree(&head(dir.path())).unwrap();
        let paths: Vec<_> = tree
            .iter()
            .map(|e| (String::from_utf8_lossy(&e.path).into_owned(), e.mode))
            .collect();
        assert!(paths.contains(&("a.txt".into(), 0o100644)));
        assert!(paths.contains(&("run.sh".into(), 0o100755)));
        assert!(paths.contains(&("link".into(), 0o120000)));
    }

    #[test]
    fn blame_reports_one_origin_per_line() {
        let dir = init();
        fs::write(dir.path().join("f"), "one\ntwo\n").unwrap();
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-q", "-m", "root"]);
        let first = GitOid::from_hex(&git(dir.path(), &["rev-parse", "HEAD"])).unwrap();
        fs::write(dir.path().join("f"), "one\nTWO\n").unwrap();
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-q", "-m", "second"]);
        let second = head(dir.path());
        let repo = GitRepository::open(dir.path()).unwrap();
        let origins = repo.blame_lines(&second, "f").unwrap();
        assert_eq!(origins, vec![(first, 0), (second.oid, 1)]);
    }
}
