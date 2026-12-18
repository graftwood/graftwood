//! Translating a git commit into the pieces of a changeset (ADR 0067, 0069).

use std::process::Command;

use graftwood_core::{ChangesetId, FileMode, RepoPath};

use crate::GitError;
use crate::reader::{Commit, GitRepository};

/// The largest author the server accepts by default (ADR 0069).
pub const MAX_AUTHOR_BYTES: usize = 1024;
/// The largest message the server accepts by default (ADR 0069).
pub const MAX_MESSAGE_BYTES: usize = 1024 * 1024;

/// The author, message and time a changeset gets from a git commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChangesetText {
    pub author: String,
    pub message: String,
    pub timestamp_secs: i64,
    /// What was converted or truncated on the way in, for the import report.
    pub converted: Vec<String>,
}

/// A change read from git, before blob content is resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RawChange {
    /// Add or modify a file, symlink or executable.
    Upsert {
        path: Vec<u8>,
        mode: u32,
        blob: graftwood_store::GitOid,
    },
    /// Remove an entry.
    Delete { path: Vec<u8> },
}

/// A change whose path and mode the model can hold.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreparedChange {
    Upsert {
        path: RepoPath,
        blob: graftwood_store::GitOid,
        mode: FileMode,
    },
    Delete {
        path: RepoPath,
    },
}

/// An entry that was skipped because the model cannot hold it (ADR 0069).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Omitted {
    /// The path as git named it, lossily decoded for display.
    pub path: String,
    /// Why it could not be imported.
    pub reason: String,
}

/// The result of translating one commit's changes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Translated {
    /// The changes that can be imported.
    pub changes: Vec<PreparedChange>,
    /// Entries the model cannot hold, when skipping was requested.
    pub omitted: Vec<Omitted>,
}

impl GitRepository {
    /// The changes between a commit and its first parent, or against the empty
    /// tree for a root commit (ADR 0067). Renames are reported as a delete
    /// and an add.
    pub fn raw_changes(&self, commit: &Commit) -> Result<Vec<RawChange>, GitError> {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(self.path()).args([
            "diff-tree",
            "-r",
            "-z",
            "--no-renames",
            "--no-commit-id",
            "--root",
        ]);
        if let Some(parent) = commit.parents.first() {
            cmd.arg(parent.to_hex());
        }
        cmd.arg(commit.oid.to_hex());
        let output = cmd.output()?;
        if !output.status.success() {
            return Err(GitError::Git(format!(
                "git diff-tree failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        parse_diff(&output.stdout)
    }
}

fn parse_diff(bytes: &[u8]) -> Result<Vec<RawChange>, GitError> {
    let mut changes = Vec::new();
    let mut tokens = bytes.split(|byte| *byte == 0);
    while let Some(header) = tokens.next() {
        if header.is_empty() {
            continue;
        }
        let path = tokens
            .next()
            .ok_or_else(|| GitError::Protocol("a diff entry has no path".into()))?;
        let header = std::str::from_utf8(header)
            .map_err(|_| GitError::Protocol("a diff header is not ASCII".into()))?;
        let fields: Vec<&str> = header.trim_start_matches(':').split(' ').collect();
        if fields.len() != 5 {
            return Err(GitError::Protocol(format!(
                "a diff header has {} fields: {header:?}",
                fields.len()
            )));
        }
        let new_mode = parse_mode(fields[1])?;
        let new_oid = parse_optional_oid(fields[3])?;
        match fields[4] {
            "A" | "M" | "T" => {
                let blob = new_oid.ok_or_else(|| {
                    GitError::Protocol(format!("{} has no new object ID", fields[4]))
                })?;
                changes.push(RawChange::Upsert {
                    path: path.to_vec(),
                    mode: new_mode,
                    blob,
                });
            }
            "D" => changes.push(RawChange::Delete {
                path: path.to_vec(),
            }),
            status => {
                return Err(GitError::Protocol(format!(
                    "diff status {status:?} is not expected without renames"
                )));
            }
        }
    }
    Ok(changes)
}

fn parse_mode(text: &str) -> Result<u32, GitError> {
    u32::from_str_radix(text, 8)
        .map_err(|_| GitError::Protocol(format!("bad git file mode {text:?}")))
}

fn parse_optional_oid(text: &str) -> Result<Option<graftwood_store::GitOid>, GitError> {
    if text.bytes().all(|byte| byte == b'0') {
        return Ok(None);
    }
    graftwood_store::GitOid::from_hex(text)
        .map(Some)
        .map_err(|err| GitError::Protocol(err.to_string()))
}

/// Turn raw diff entries into model paths and modes, applying the policy for
/// content the model cannot hold (ADR 0069).
///
/// With `skip_unrepresentable` the offending entries are returned in
/// `omitted`; without it the first one fails the translation.
pub fn translate_changes(
    raw: Vec<RawChange>,
    skip_unrepresentable: bool,
) -> Result<Translated, GitError> {
    let mut translated = Translated::default();
    for change in raw {
        match prepare(change) {
            Ok(change) => translated.changes.push(change),
            Err((path, reason)) if skip_unrepresentable => {
                translated.omitted.push(Omitted { path, reason });
            }
            Err((path, reason)) => return Err(GitError::Unrepresentable { path, reason }),
        }
    }
    Ok(translated)
}

fn prepare(change: RawChange) -> Result<PreparedChange, (String, String)> {
    match change {
        RawChange::Upsert { path, mode, blob } => {
            let path = prepare_path(&path)?;
            let mode = file_mode(mode).map_err(|reason| (path.as_str().to_string(), reason))?;
            Ok(PreparedChange::Upsert { path, blob, mode })
        }
        RawChange::Delete { path } => Ok(PreparedChange::Delete {
            path: prepare_path(&path)?,
        }),
    }
}

fn prepare_path(bytes: &[u8]) -> Result<RepoPath, (String, String)> {
    let text = std::str::from_utf8(bytes).map_err(|_| {
        (
            String::from_utf8_lossy(bytes).into_owned(),
            "the path is not valid UTF-8".to_string(),
        )
    })?;
    RepoPath::new(text).map_err(|err| (text.to_string(), err.to_string()))
}

/// Map a git mode to the model's three, for verification and tests.
pub fn git_file_mode(mode: u32) -> Result<FileMode, String> {
    file_mode(mode)
}

/// Map the modes git stores to the model's three (ADR 0007, 0067).
fn file_mode(mode: u32) -> Result<FileMode, String> {
    match mode {
        0o100644 => Ok(FileMode::Regular),
        0o100755 => Ok(FileMode::Executable),
        0o120000 => Ok(FileMode::Symlink),
        0o160000 => Err("a submodule (gitlink) has no representation".to_string()),
        other => Err(format!("git file mode {other:o} has no representation")),
    }
}

/// Map every parent of a commit to its changeset, in git's order (ADR 0067).
///
/// The first is the diff base; the rest are merge parents. A parent that has
/// not been imported is an error: the log must be written parents-first.
pub fn mapped_parents(
    commit: &Commit,
    map: impl Fn(&graftwood_store::GitOid) -> Option<ChangesetId>,
) -> Result<Vec<ChangesetId>, GitError> {
    commit
        .parents
        .iter()
        .map(|oid| map(oid).ok_or(GitError::MissingParent(*oid)))
        .collect()
}

/// The changeset metadata a commit maps to (ADR 0067, 0069).
///
/// Invalid UTF-8 is decoded lossily, an empty author becomes `unknown`, and an
/// oversized author or message is truncated at a UTF-8 boundary. All three are
/// deterministic, so a re-import produces the same changeset.
pub fn changeset_text(commit: &Commit) -> ChangesetText {
    let mut converted = Vec::new();
    let mut author = String::from_utf8_lossy(&commit.author).into_owned();
    if std::str::from_utf8(&commit.author).is_err() {
        converted.push("author had non-UTF-8 bytes, replaced".to_string());
    }
    if author.len() > MAX_AUTHOR_BYTES {
        author = limit_utf8(&author, MAX_AUTHOR_BYTES);
        converted.push(format!("author truncated to {MAX_AUTHOR_BYTES} bytes"));
    }
    let author = if author.is_empty() {
        "unknown".to_string()
    } else {
        author
    };
    let mut message = String::from_utf8_lossy(&commit.message).into_owned();
    if std::str::from_utf8(&commit.message).is_err() {
        converted.push("message had non-UTF-8 bytes, replaced".to_string());
    }
    if message.len() > MAX_MESSAGE_BYTES {
        message = limit_utf8(&message, MAX_MESSAGE_BYTES);
        converted.push(format!("message truncated to {MAX_MESSAGE_BYTES} bytes"));
    }
    ChangesetText {
        author,
        message,
        timestamp_secs: commit.author_time,
        converted,
    }
}

fn limit_utf8(text: &str, max_bytes: usize) -> String {
    if text.len() <= max_bytes {
        return text.to_string();
    }
    let mut end = max_bytes;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::Path;
    use std::process::Command;

    use graftwood_core::FileMode;
    use graftwood_store::GitOid;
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

    fn commit(dir: &Path, message: &str) -> Commit {
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", message]);
        let oid = GitOid::from_hex(&git(dir, &["rev-parse", "HEAD"])).unwrap();
        let repo = GitRepository::open(dir).unwrap();
        repo.commit(&oid).unwrap()
    }

    fn head(dir: &Path) -> Commit {
        let oid = GitOid::from_hex(&git(dir, &["rev-parse", "HEAD"])).unwrap();
        GitRepository::open(dir).unwrap().commit(&oid).unwrap()
    }

    fn prepare_commit(dir: &Path, commit: &Commit, skip: bool) -> Translated {
        let repo = GitRepository::open(dir).unwrap();
        translate_changes(repo.raw_changes(commit).unwrap(), skip).unwrap()
    }

    fn paths(translated: &Translated) -> Vec<(&str, bool)> {
        translated
            .changes
            .iter()
            .map(|change| match change {
                PreparedChange::Upsert { path, .. } => (path.as_str(), true),
                PreparedChange::Delete { path } => (path.as_str(), false),
            })
            .collect()
    }

    #[test]
    fn a_root_commit_is_a_set_of_adds() {
        let dir = init();
        write(dir.path(), "a.txt", "one\n");
        write(dir.path(), "run.sh", "echo\n");
        fs::set_permissions(
            dir.path().join("run.sh"),
            std::os::unix::fs::PermissionsExt::from_mode(0o755),
        )
        .unwrap();
        std::os::unix::fs::symlink("a.txt", dir.path().join("link")).unwrap();
        let root = commit(dir.path(), "root");

        let translated = prepare_commit(dir.path(), &root, false);
        let mut entries: Vec<_> = translated
            .changes
            .iter()
            .map(|change| match change {
                PreparedChange::Upsert { path, mode, .. } => (path.as_str(), *mode),
                PreparedChange::Delete { .. } => panic!("root commit has a delete"),
            })
            .collect();
        entries.sort_by_key(|(path, _)| *path);
        assert_eq!(
            entries,
            vec![
                ("a.txt", FileMode::Regular),
                ("link", FileMode::Symlink),
                ("run.sh", FileMode::Executable),
            ]
        );
    }

    #[test]
    fn a_later_commit_is_the_diff_against_its_first_parent() {
        let dir = init();
        write(dir.path(), "a.txt", "one\n");
        let root = commit(dir.path(), "root");
        write(dir.path(), "a.txt", "two\n");
        write(dir.path(), "b.txt", "new\n");
        fs::remove_file(dir.path().join("a.txt")).unwrap();
        fs::write(dir.path().join("a.txt"), "two\n").unwrap();
        let second = commit(dir.path(), "second");

        let translated = prepare_commit(dir.path(), &second, false);
        assert_eq!(
            translated.changes,
            vec![
                PreparedChange::Upsert {
                    path: RepoPath::new("a.txt").unwrap(),
                    blob: graftwood_store::GitOid::from_hex(&git(
                        dir.path(),
                        &["rev-parse", "HEAD:a.txt"]
                    ))
                    .unwrap(),
                    mode: FileMode::Regular,
                },
                PreparedChange::Upsert {
                    path: RepoPath::new("b.txt").unwrap(),
                    blob: graftwood_store::GitOid::from_hex(&git(
                        dir.path(),
                        &["rev-parse", "HEAD:b.txt"]
                    ))
                    .unwrap(),
                    mode: FileMode::Regular,
                },
            ]
        );
        assert_ne!(root.oid, second.oid);
    }

    #[test]
    fn deletes_are_deletes() {
        let dir = init();
        write(dir.path(), "a.txt", "one\n");
        write(dir.path(), "b.txt", "two\n");
        let _root = commit(dir.path(), "root");
        fs::remove_file(dir.path().join("b.txt")).unwrap();
        let second = commit(dir.path(), "drop b");

        let translated = prepare_commit(dir.path(), &second, false);
        assert_eq!(
            translated.changes,
            vec![PreparedChange::Delete {
                path: RepoPath::new("b.txt").unwrap(),
            }]
        );
    }

    #[test]
    fn a_merge_records_the_first_parent_diff() {
        let dir = init();
        write(dir.path(), "a.txt", "one\n");
        let root = commit(dir.path(), "root");
        write(dir.path(), "b.txt", "two\n");
        let _main = commit(dir.path(), "main");
        git(
            dir.path(),
            &["checkout", "-q", "-b", "side", &root.oid.to_hex()],
        );
        write(dir.path(), "c.txt", "three\n");
        let _side = commit(dir.path(), "side");
        git(dir.path(), &["checkout", "-q", "main"]);
        git(
            dir.path(),
            &["merge", "-q", "--no-ff", "side", "-m", "merge"],
        );
        let merge = head(dir.path());

        let translated = prepare_commit(dir.path(), &merge, false);
        assert_eq!(paths(&translated), vec![("c.txt", true)]);
    }

    #[test]
    fn an_octopus_merge_keeps_every_parent_in_order() {
        use std::collections::HashMap;

        let dir = init();
        write(dir.path(), "a.txt", "one\n");
        let root = commit(dir.path(), "root");
        write(dir.path(), "b.txt", "two\n");
        let _main = commit(dir.path(), "main");

        git(
            dir.path(),
            &["checkout", "-q", "-b", "side1", &root.oid.to_hex()],
        );
        write(dir.path(), "c.txt", "three\n");
        let side1 = commit(dir.path(), "side1");
        git(
            dir.path(),
            &["checkout", "-q", "-b", "side2", &root.oid.to_hex()],
        );
        write(dir.path(), "d.txt", "four\n");
        let side2 = commit(dir.path(), "side2");
        git(dir.path(), &["checkout", "-q", "main"]);
        git(
            dir.path(),
            &["merge", "-q", "--no-ff", "side1", "side2", "-m", "octopus"],
        );
        let merge = head(dir.path());

        assert_eq!(merge.parents.len(), 3);
        assert_eq!(merge.parents[1], side1.oid);
        assert_eq!(merge.parents[2], side2.oid);

        let translated = prepare_commit(dir.path(), &merge, false);
        let mut names: Vec<_> = translated
            .changes
            .iter()
            .map(|change| match change {
                PreparedChange::Upsert { path, .. } => path.as_str(),
                PreparedChange::Delete { .. } => panic!("octopus merge has a delete"),
            })
            .collect();
        names.sort_unstable();
        assert_eq!(names, vec!["c.txt", "d.txt"]);

        let map: HashMap<_, _> = merge
            .parents
            .iter()
            .enumerate()
            .map(|(index, oid)| (*oid, ChangesetId::from_bytes([index as u8; 32])))
            .collect();
        let parents = mapped_parents(&merge, |oid| map.get(oid).copied()).unwrap();
        assert_eq!(
            parents,
            vec![
                ChangesetId::from_bytes([0; 32]),
                ChangesetId::from_bytes([1; 32]),
                ChangesetId::from_bytes([2; 32]),
            ]
        );

        let err = mapped_parents(&merge, |_| None).unwrap_err();
        assert!(matches!(err, GitError::MissingParent(_)), "{err}");
    }

    #[test]
    fn a_symlink_becoming_a_file_is_an_upsert() {
        let dir = init();
        std::os::unix::fs::symlink("a.txt", dir.path().join("link")).unwrap();
        let _root = commit(dir.path(), "root");
        fs::remove_file(dir.path().join("link")).unwrap();
        write(dir.path(), "link", "now a file\n");
        let second = commit(dir.path(), "typechange");

        let translated = prepare_commit(dir.path(), &second, false);
        assert!(
            matches!(
                &translated.changes[..],
                [PreparedChange::Upsert {
                    mode: FileMode::Regular,
                    ..
                }]
            ),
            "{:?}",
            translated.changes
        );
    }

    #[test]
    fn a_submodule_fails_or_is_omitted() {
        let dir = init();
        write(dir.path(), "a.txt", "one\n");
        let _root = commit(dir.path(), "root");
        let target = git(dir.path(), &["rev-parse", "HEAD"]);
        git(
            dir.path(),
            &[
                "update-index",
                "--add",
                "--cacheinfo",
                &format!("160000,{target},sub"),
            ],
        );
        git(dir.path(), &["commit", "-q", "-m", "submodule"]);
        let sub = head(dir.path());

        let repo = GitRepository::open(dir.path()).unwrap();
        let raw = repo.raw_changes(&sub).unwrap();
        let err = translate_changes(raw.clone(), false).unwrap_err();
        assert!(matches!(err, GitError::Unrepresentable { .. }), "{err}");
        let skipped = translate_changes(raw, true).unwrap();
        assert_eq!(skipped.changes.len(), 0);
        assert_eq!(skipped.omitted.len(), 1);
        assert!(skipped.omitted[0].reason.contains("submodule"));
    }

    #[test]
    fn a_non_utf8_path_fails_or_is_omitted() {
        let blob = GitOid::from_bytes(&[0x11; 20]).unwrap();
        let raw = vec![RawChange::Upsert {
            path: b"bad-\xff.txt".to_vec(),
            mode: 0o100644,
            blob,
        }];

        let err = translate_changes(raw.clone(), false).unwrap_err();
        assert!(matches!(err, GitError::Unrepresentable { .. }), "{err}");
        let skipped = translate_changes(raw, true).unwrap();
        assert_eq!(skipped.changes.len(), 0);
        assert_eq!(skipped.omitted.len(), 1);
        assert!(skipped.omitted[0].reason.contains("UTF-8"));
    }

    #[test]
    fn metadata_is_converted_deterministically() {
        let commit = Commit {
            oid: GitOid::from_bytes(&[1; 20]).unwrap(),
            tree: GitOid::from_bytes(&[2; 20]).unwrap(),
            parents: vec![],
            author: b"Name <email>".to_vec(),
            author_time: 1_700_000_000,
            message: b"subject\n\nbody\n".to_vec(),
        };
        assert_eq!(
            changeset_text(&commit),
            ChangesetText {
                author: "Name <email>".into(),
                message: "subject\n\nbody\n".into(),
                timestamp_secs: 1_700_000_000,
                converted: vec![],
            }
        );

        let empty = Commit {
            author: vec![],
            message: vec![],
            ..commit.clone()
        };
        assert_eq!(changeset_text(&empty).author, "unknown");

        let invalid = Commit {
            author: b"Bad \xff Name".to_vec(),
            message: b"bad \xff message".to_vec(),
            ..commit
        };
        let text = changeset_text(&invalid);
        assert!(text.author.contains('\u{fffd}'), "{}", text.author);
        assert!(text.message.contains('\u{fffd}'), "{}", text.message);
        assert_eq!(text.converted.len(), 2, "{:?}", text.converted);
    }

    #[test]
    fn oversized_metadata_is_truncated_at_a_boundary() {
        let mut author = "a".repeat(MAX_AUTHOR_BYTES - 1);
        author.push('é');
        let mut message = "m".repeat(MAX_MESSAGE_BYTES - 1);
        message.push('é');
        let commit = Commit {
            oid: GitOid::from_bytes(&[1; 20]).unwrap(),
            tree: GitOid::from_bytes(&[2; 20]).unwrap(),
            parents: vec![],
            author: author.into_bytes(),
            author_time: 0,
            message: message.into_bytes(),
        };
        let text = changeset_text(&commit);
        assert_eq!(text.author.len(), MAX_AUTHOR_BYTES - 1);
        assert_eq!(text.message.len(), MAX_MESSAGE_BYTES - 1);
        assert!(text.message.is_char_boundary(text.message.len()));
        assert_eq!(text.converted.len(), 2, "{:?}", text.converted);
    }

    #[test]
    fn modes_map_to_the_three_file_kinds() {
        assert_eq!(file_mode(0o100644).unwrap(), FileMode::Regular);
        assert_eq!(file_mode(0o100755).unwrap(), FileMode::Executable);
        assert_eq!(file_mode(0o120000).unwrap(), FileMode::Symlink);
        assert!(file_mode(0o160000).is_err());
        assert!(file_mode(0o040000).is_err());
    }

    #[test]
    fn the_diff_parser_reads_statuses_from_git() {
        // The parser is covered end to end above; this pins the token shape it
        // expects, so a change in git's -z output is named rather than silent.
        let raw = parse_diff(
            b":000000 100644 0000000000000000000000000000000000000000 \
              1111111111111111111111111111111111111111 A\0a.txt\0\
              :100644 000000 2222222222222222222222222222222222222222 \
              0000000000000000000000000000000000000000 D\0b.txt\0",
        )
        .unwrap();
        assert_eq!(raw.len(), 2);
        assert!(matches!(raw[0], RawChange::Upsert { .. }));
        assert!(matches!(raw[1], RawChange::Delete { .. }));
    }

    #[test]
    fn the_diff_parser_ignores_the_null_object_id_for_adds() {
        let raw = parse_diff(
            b":000000 100644 0000000000000000000000000000000000000000 \
              1111111111111111111111111111111111111111 A\0a\0",
        )
        .unwrap();
        match &raw[0] {
            RawChange::Upsert { blob, .. } => assert_eq!(blob.to_hex(), "11".repeat(20)),
            other => panic!("{other:?}"),
        }
    }
}
