//! Planning an incremental import (task 10.10).

use std::process::Command;

use graftwood_store::GitOid;

use crate::GitError;
use crate::reader::GitRepository;

/// One ref, its current git tip, and the tip a previous import left for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RefTip {
    /// The full git ref name, such as `refs/heads/main`.
    pub name: String,
    /// The commit the ref names now.
    pub current: GitOid,
    /// The commit the last import mapped the corresponding graftwood ref to,
    /// or `None` when the ref is new.
    pub previous: Option<GitOid>,
}

/// What a re-import has to read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ImportPlan {
    /// Tips whose history should be read.
    pub tips: Vec<GitOid>,
    /// Commits already imported; their ancestors are skipped.
    pub stop: Vec<GitOid>,
    /// Refs whose new tip is not a descendant of the old one (a force-push).
    pub rewritten: Vec<Rewritten>,
}

/// A ref whose history was rewritten.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Rewritten {
    pub name: String,
    pub previous: GitOid,
    pub current: GitOid,
}

impl ImportPlan {
    /// True when there is nothing new to read.
    pub fn is_empty(&self) -> bool {
        self.tips.is_empty()
    }
}

impl GitRepository {
    /// Whether `ancestor` is reachable from `descendant`.
    pub fn is_ancestor(&self, ancestor: &GitOid, descendant: &GitOid) -> Result<bool, GitError> {
        let output = Command::new("git")
            .arg("-C")
            .arg(self.path())
            .args([
                "merge-base",
                "--is-ancestor",
                &ancestor.to_hex(),
                &descendant.to_hex(),
            ])
            .output()?;
        match output.status.code() {
            Some(0) => Ok(true),
            Some(1) => Ok(false),
            _ => Err(GitError::Git(format!(
                "git merge-base --is-ancestor failed: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            ))),
        }
    }
}

/// Work out which commits a re-import needs (task 10.10).
///
/// A new ref is read in full. A ref that moved forward is read from its old
/// tip. A ref whose new tip is not a descendant of the old one is recorded in
/// `rewritten`: its new history is still read, but the importer must not move
/// the graftwood ref, because that would drop work the server may already hold.
pub fn plan_import(repo: &GitRepository, refs: &[RefTip]) -> Result<ImportPlan, GitError> {
    let mut plan = ImportPlan::default();
    for tip in refs {
        match tip.previous {
            None => push_unique(&mut plan.tips, tip.current),
            Some(previous) if previous == tip.current => {}
            Some(previous) => {
                push_unique(&mut plan.stop, previous);
                push_unique(&mut plan.tips, tip.current);
                if !repo.is_ancestor(&previous, &tip.current)? {
                    plan.rewritten.push(Rewritten {
                        name: tip.name.clone(),
                        previous,
                        current: tip.current,
                    });
                }
            }
        }
    }
    Ok(plan)
}

fn push_unique(ids: &mut Vec<GitOid>, id: GitOid) {
    if !ids.contains(&id) {
        ids.push(id);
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

    fn commit(dir: &Path, name: &str) -> GitOid {
        fs::write(dir.join(name), "x\n").unwrap();
        git(dir, &["add", "-A"]);
        git(dir, &["commit", "-q", "-m", name]);
        GitOid::from_hex(&git(dir, &["rev-parse", "HEAD"])).unwrap()
    }

    fn tip(name: &str, current: GitOid, previous: Option<GitOid>) -> RefTip {
        RefTip {
            name: name.into(),
            current,
            previous,
        }
    }

    #[test]
    fn a_new_ref_is_read_in_full() {
        let dir = init();
        let head = commit(dir.path(), "a");
        let repo = GitRepository::open(dir.path()).unwrap();
        let plan = plan_import(&repo, &[tip("refs/heads/main", head, None)]).unwrap();
        assert_eq!(plan.tips, vec![head]);
        assert!(plan.stop.is_empty());
        assert!(plan.rewritten.is_empty());
    }

    #[test]
    fn an_unchanged_ref_has_nothing_to_read() {
        let dir = init();
        let head = commit(dir.path(), "a");
        let repo = GitRepository::open(dir.path()).unwrap();
        let plan = plan_import(&repo, &[tip("refs/heads/main", head, Some(head))]).unwrap();
        assert!(plan.is_empty());
    }

    #[test]
    fn a_ref_that_moved_forward_stops_at_its_old_tip() {
        let dir = init();
        let first = commit(dir.path(), "a");
        let second = commit(dir.path(), "b");
        let repo = GitRepository::open(dir.path()).unwrap();
        let plan = plan_import(&repo, &[tip("refs/heads/main", second, Some(first))]).unwrap();
        assert_eq!(plan.tips, vec![second]);
        assert_eq!(plan.stop, vec![first]);
        assert!(plan.rewritten.is_empty());
    }

    #[test]
    fn a_rewritten_ref_is_reported_not_hidden() {
        let dir = init();
        commit(dir.path(), "a");
        git(dir.path(), &["checkout", "-q", "-b", "side"]);
        let side = commit(dir.path(), "side");
        git(dir.path(), &["checkout", "-q", "main"]);
        let main = commit(dir.path(), "main");

        let repo = GitRepository::open(dir.path()).unwrap();
        let plan = plan_import(&repo, &[tip("refs/heads/main", main, Some(side))]).unwrap();
        assert_eq!(plan.tips, vec![main]);
        assert_eq!(plan.stop, vec![side]);
        assert_eq!(
            plan.rewritten,
            vec![Rewritten {
                name: "refs/heads/main".into(),
                previous: side,
                current: main,
            }]
        );
        assert!(!repo.is_ancestor(&side, &main).unwrap());
    }

    #[test]
    fn refs_sharing_a_tip_are_read_once() {
        let dir = init();
        let head = commit(dir.path(), "a");
        let repo = GitRepository::open(dir.path()).unwrap();
        let plan = plan_import(
            &repo,
            &[
                tip("refs/heads/main", head, None),
                tip("refs/heads/release/1", head, None),
            ],
        )
        .unwrap();
        assert_eq!(plan.tips, vec![head]);
    }
}
