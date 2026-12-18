//! Reading git refs and deciding which become graftwood refs (ADR 0071).

use std::process::Command;

use graftwood_core::RefName;
use graftwood_store::GitOid;

use crate::GitError;
use crate::reader::GitRepository;

/// What kind of git ref this is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GitRefKind {
    Branch,
    LightweightTag,
    AnnotatedTag,
}

/// A ref read from git.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GitRef {
    /// The full git name, such as `refs/heads/main`.
    pub name: String,
    /// The object the ref names (for an annotated tag, the tag object).
    pub target: GitOid,
    /// The commit the ref resolves to, if it resolves to one.
    pub peeled: Option<GitOid>,
    pub kind: GitRefKind,
}

impl GitRef {
    /// The commit this ref names, for importing its history.
    pub fn commit_target(&self) -> Option<GitOid> {
        self.peeled
    }
}

impl GitRepository {
    /// Every branch and tag, with annotated tags peeled to their commit.
    pub fn refs(&self) -> Result<Vec<GitRef>, GitError> {
        let mut cmd = Command::new("git");
        cmd.arg("-C").arg(self.path()).args([
            "for-each-ref",
            "--format=%(refname)%00%(objectname)%00%(objecttype)%00%(*objectname)%00%(*objecttype)",
            "refs/heads",
            "refs/tags",
        ]);
        let output = cmd.output()?;
        if !output.status.success() {
            return Err(GitError::Git(format!(
                "git for-each-ref failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )));
        }
        let text = std::str::from_utf8(&output.stdout).map_err(|_| GitError::Unrepresentable {
            path: "a git ref name".into(),
            reason: "it is not valid UTF-8".into(),
        })?;
        let mut refs = Vec::new();
        for line in text.lines().filter(|line| !line.is_empty()) {
            let fields: Vec<&str> = line.split('\0').collect();
            if fields.len() != 5 {
                return Err(GitError::Protocol(format!(
                    "a ref has {} fields: {line:?}",
                    fields.len()
                )));
            }
            let target = parse_oid(fields[1])?;
            let object_type = fields[2];
            let peeled_type = fields[4];
            let peeled = match object_type {
                "commit" => Some(target),
                "tag" if peeled_type == "commit" => Some(parse_oid(fields[3])?),
                _ => None,
            };
            let kind = if object_type == "tag" {
                GitRefKind::AnnotatedTag
            } else if fields[0].starts_with("refs/heads/") {
                GitRefKind::Branch
            } else {
                GitRefKind::LightweightTag
            };
            refs.push(GitRef {
                name: fields[0].to_string(),
                target,
                peeled,
                kind,
            });
        }
        Ok(refs)
    }
}

fn parse_oid(text: &str) -> Result<GitOid, GitError> {
    GitOid::from_hex(text).map_err(|err| GitError::Protocol(err.to_string()))
}

/// The graftwood ref a git branch becomes, if any (ADR 0071).
///
/// `refs/heads/main` becomes `main` and `refs/heads/release/X` becomes
/// `release/X`. Every other branch, and every tag, has no ref.
pub fn graftwood_ref(name: &str) -> Option<RefName> {
    let candidate = if name == "refs/heads/main" {
        "main".to_string()
    } else {
        let rest = name.strip_prefix("refs/heads/release/")?;
        format!("release/{rest}")
    };
    RefName::new(&candidate).ok()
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
        fs::write(dir.path().join("a.txt"), "one\n").unwrap();
        git(dir.path(), &["add", "-A"]);
        git(dir.path(), &["commit", "-q", "-m", "root"]);
        dir
    }

    fn by_name<'a>(refs: &'a [GitRef], name: &str) -> &'a GitRef {
        refs.iter().find(|r| r.name == name).expect(name)
    }

    #[test]
    fn branches_and_tags_are_read_and_tags_are_peeled() {
        let dir = init();
        git(dir.path(), &["branch", "release/1.0"]);
        git(dir.path(), &["branch", "release/v2/hotfix"]);
        git(dir.path(), &["branch", "feature/x"]);
        git(dir.path(), &["tag", "light"]);
        git(dir.path(), &["tag", "-a", "annotated", "-m", "a tag"]);

        let repo = GitRepository::open(dir.path()).unwrap();
        let refs = repo.refs().unwrap();
        let head = GitOid::from_hex(&git(dir.path(), &["rev-parse", "HEAD"])).unwrap();
        assert_eq!(refs.len(), 6);

        let main = by_name(&refs, "refs/heads/main");
        assert_eq!(main.kind, GitRefKind::Branch);
        assert_eq!(main.commit_target(), Some(head));

        assert_eq!(
            by_name(&refs, "refs/heads/release/1.0").kind,
            GitRefKind::Branch
        );
        assert_eq!(
            by_name(&refs, "refs/heads/feature/x").kind,
            GitRefKind::Branch
        );

        let light = by_name(&refs, "refs/tags/light");
        assert_eq!(light.kind, GitRefKind::LightweightTag);
        assert_eq!(light.commit_target(), Some(head));

        let annotated = by_name(&refs, "refs/tags/annotated");
        assert_eq!(annotated.kind, GitRefKind::AnnotatedTag);
        assert_eq!(annotated.commit_target(), Some(head));
        assert_ne!(
            annotated.target, head,
            "the tag object is a different object"
        );
    }

    #[test]
    fn a_tag_that_does_not_point_at_a_commit_has_no_commit_target() {
        let dir = init();
        let blob = git(dir.path(), &["rev-parse", "HEAD:a.txt"]);
        git(dir.path(), &["tag", "blobtag", &blob]);
        // An annotated tag pointing at the same blob also has no commit.
        git(dir.path(), &["tag", "-a", "anntag", "-m", "blob", &blob]);

        let repo = GitRepository::open(dir.path()).unwrap();
        let refs = repo.refs().unwrap();
        assert_eq!(by_name(&refs, "refs/tags/blobtag").commit_target(), None);
        assert_eq!(by_name(&refs, "refs/tags/anntag").commit_target(), None);
    }

    #[test]
    fn only_main_and_release_branches_map_to_refs() {
        assert_eq!(
            graftwood_ref("refs/heads/main").map(|r| r.to_string()),
            Some("main".into())
        );
        assert_eq!(
            graftwood_ref("refs/heads/release/1.2").map(|r| r.to_string()),
            Some("release/1.2".into())
        );
        assert_eq!(
            graftwood_ref("refs/heads/release/v2/hotfix").map(|r| r.to_string()),
            Some("release/v2/hotfix".into())
        );
        for ignored in [
            "refs/heads/release",
            "refs/heads/release/",
            "refs/heads/feature/x",
            "refs/tags/v1",
            "refs/heads/mainline",
        ] {
            assert_eq!(graftwood_ref(ignored), None, "{ignored}");
        }
    }
}
