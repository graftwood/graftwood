//! Verifying an import against git (task 10.12).

use std::collections::{BTreeMap, HashMap};

use graftwood_client::Client;
use graftwood_core::{
    BlobId, ChangesetId, FileMode, GitOid, MAX_BLOB_SIZE, RepoId, RepoPath, TreeEntry, TreeId,
};
use graftwood_git::{BlobReader, GitRepository, RawTreeEntry, git_file_mode, graftwood_ref};
use graftwood_proto::{DiffEntry, FileBlame};
use serde_json::json;

use crate::ctx::Ctx;
use crate::report::{CliError, ErrorKind, Report};

type Result<T> = std::result::Result<T, CliError>;

/// One difference between git and graftwood.
struct Problem {
    commit: String,
    path: Option<String>,
    what: String,
}

pub fn verify_import_cmd(
    ctx: &Ctx,
    path: &std::path::Path,
    all_refs: bool,
    skip_unrepresentable: bool,
    every: usize,
    content: usize,
    blame: usize,
) -> Result<Report> {
    let every = every.max(1);
    let config = ctx.config(None)?;
    let repo = config.require_repo()?.clone();
    let mut client = ctx.connect(&config)?;
    let dir = if path.is_absolute() {
        path.to_path_buf()
    } else {
        ctx.dir.join(path)
    };
    let git = GitRepository::open(&dir)?;
    let refs = git.refs()?;

    let mut tips = Vec::new();
    for r in &refs {
        if graftwood_ref(&r.name).is_none() && !all_refs {
            continue;
        }
        if let Some(tip) = r.commit_target()
            && !tips.contains(&tip)
        {
            tips.push(tip);
        }
    }
    if tips.is_empty() {
        return Err(CliError::new(
            ErrorKind::Failed,
            "there is nothing to verify: no imported refs",
        )
        .next("choose --all-refs, or import the repository first"));
    }

    let mut mapped: HashMap<GitOid, ChangesetId> = HashMap::new();
    let mut problems = Vec::new();
    let mut trees = 0u64;
    let mut diffs = 0u64;
    let mut contents = 0u64;
    let mut blames = 0u64;
    let mut total_commits = 0u64;
    let mut blobs = BlobReader::open(&git, MAX_BLOB_SIZE)?;
    let mut stream = git.commits(&tips, &[]).map_err(CliError::from)?;
    let mut index = 0usize;

    loop {
        let mut window = Vec::new();
        while window.len() < 500 {
            match stream.next() {
                Some(Ok(commit)) => window.push(commit),
                Some(Err(err)) => return Err(err.into()),
                None => break,
            }
        }
        if window.is_empty() {
            break;
        }
        total_commits += window.len() as u64;
        let oids: Vec<GitOid> = window.iter().map(|c| c.oid).collect();
        let found = client.changesets_for_git(&repo, &oids)?;
        for (commit, changeset) in window.iter().zip(found) {
            if let Some(changeset) = changeset {
                mapped.insert(commit.oid, changeset);
            }
        }
        let mut missing: Vec<GitOid> = window
            .iter()
            .flat_map(|commit| commit.parents.iter().copied())
            .filter(|parent| !mapped.contains_key(parent))
            .collect();
        missing.sort();
        missing.dedup();
        if !missing.is_empty() {
            let found = client.changesets_for_git(&repo, &missing)?;
            for (oid, changeset) in missing.iter().zip(found) {
                if let Some(changeset) = changeset {
                    mapped.insert(*oid, changeset);
                }
            }
        }

        for commit in &window {
            let short = &commit.oid.to_hex()[..12];
            if let Some(&changeset) = mapped.get(&commit.oid) {
                // First-parent history and merge parents, in order.
                if let Some(stored) = client.get_changeset(&repo, &changeset)? {
                    let mut expected = Vec::new();
                    for parent in &commit.parents {
                        match mapped.get(parent) {
                            Some(changeset) => expected.push(*changeset),
                            None => problems.push(Problem {
                                commit: short.into(),
                                path: None,
                                what: format!("parent {} was not imported", &parent.to_hex()[..12]),
                            }),
                        }
                    }
                    if stored.parents() != expected.as_slice() {
                        problems.push(Problem {
                            commit: short.into(),
                            path: None,
                            what: "parents differ from git".into(),
                        });
                    }
                } else {
                    problems.push(Problem {
                        commit: short.into(),
                        path: None,
                        what: "the mapped changeset is missing".into(),
                    });
                    index += 1;
                    continue;
                }

                // The diff against the first parent.
                if let Some(parent) = commit.parents.first()
                    && let Some(&parent_changeset) = mapped.get(parent)
                {
                    diffs += 1;
                    let git_changes = git.raw_changes(commit).map_err(CliError::from)?;
                    let server_changes =
                        client.diff_changesets(&repo, &parent_changeset, &changeset)?;
                    compare_diffs(
                        short,
                        &git_changes,
                        &server_changes,
                        skip_unrepresentable,
                        &mut problems,
                    );
                }

                // The whole tree, on the sampled commits.
                if index.is_multiple_of(every) {
                    trees += 1;
                    let git_tree = git_tree(
                        &git.raw_tree(commit).map_err(CliError::from)?,
                        skip_unrepresentable,
                        short,
                        &mut problems,
                    );
                    let root = client.get_root_tree(&repo, &changeset)?;
                    let server_tree = match root {
                        Some(root) => flatten(&mut client, &repo, root)?,
                        None => BTreeMap::new(),
                    };
                    compare_trees(
                        short,
                        &git_tree,
                        &server_tree,
                        content,
                        &mut blobs,
                        &mut client,
                        &repo,
                        &mut contents,
                        &mut problems,
                    )?;
                }
            } else {
                problems.push(Problem {
                    commit: short.into(),
                    path: None,
                    what: "the commit was not imported".into(),
                });
            }
            index += 1;
        }
    }

    // Blame on a sample of paths at each tip.
    for tip in &tips {
        if blame == 0 {
            break;
        }
        let Some(&changeset) = mapped.get(tip) else {
            continue;
        };
        let commit = git.commit(tip).map_err(CliError::from)?;
        let tree = git.raw_tree(&commit).map_err(CliError::from)?;
        for entry in tree.iter().take(blame) {
            let Ok(path) = std::str::from_utf8(&entry.path) else {
                if !skip_unrepresentable {
                    problems.push(Problem {
                        commit: tip.to_hex()[..12].to_string(),
                        path: None,
                        what: "a blame path is not valid UTF-8".into(),
                    });
                }
                continue;
            };
            let path_text = path;
            let path = RepoPath::new(path_text)
                .map_err(|err| CliError::new(ErrorKind::Failed, err.to_string()))?;
            let Some(server) = client.blame(&repo, &changeset, &path)? else {
                continue;
            };
            let FileBlame::Lines(runs) = server else {
                continue;
            };
            blames += 1;
            let expected = git
                .blame_lines(&commit, path_text)
                .map_err(CliError::from)?;
            let mut actual = Vec::new();
            for run in runs {
                for offset in 0..run.len {
                    actual.push((run.origin, run.origin_line + offset));
                }
            }
            if expected.len() != actual.len() {
                problems.push(Problem {
                    commit: tip.to_hex()[..12].to_string(),
                    path: Some(path_text.into()),
                    what: format!(
                        "git blames {} lines, graftwood {}",
                        expected.len(),
                        actual.len()
                    ),
                });
                continue;
            }
            for (line, ((git_origin, git_origin_line), (server_origin, server_line))) in
                expected.iter().zip(actual).enumerate()
            {
                match mapped.get(git_origin) {
                    Some(server_changeset)
                        if *server_changeset == server_origin
                            && *git_origin_line == server_line => {}
                    Some(_) => problems.push(Problem {
                        commit: tip.to_hex()[..12].to_string(),
                        path: Some(path_text.into()),
                        what: format!("line {} has a different origin", line + 1),
                    }),
                    None => problems.push(Problem {
                        commit: tip.to_hex()[..12].to_string(),
                        path: Some(path_text.into()),
                        what: format!(
                            "line {} is blamed to git commit {}, which was not imported",
                            line + 1,
                            &git_origin.to_hex()[..12]
                        ),
                    }),
                }
            }
        }
    }

    let human = if problems.is_empty() {
        format!(
            "Import matches git: {} commits, {} trees, {} diffs, {} sampled files, {} blames\n",
            total_commits, trees, diffs, contents, blames
        )
    } else {
        let mut text = format!(
            "{} problems in {} commits ({} trees, {} diffs checked)\n",
            problems.len(),
            total_commits,
            trees,
            diffs
        );
        for problem in problems.iter().take(20) {
            text.push_str(&format!(
                "{} {}: {}\n",
                problem.commit,
                problem.path.as_deref().unwrap_or("-"),
                problem.what
            ));
        }
        text
    };
    let exit = u8::from(!problems.is_empty());
    Ok(Report::new(
        "verify-import",
        human,
        json!({
            "repo": repo.as_str(),
            "commits": total_commits,
            "trees": trees,
            "diffs": diffs,
            "contents": contents,
            "blames": blames,
            "problems": problems
                .iter()
                .map(|p| json!({"commit": p.commit, "path": p.path, "problem": p.what}))
                .collect::<Vec<_>>(),
        }),
    )
    .with_exit(exit))
}

/// The git tree as (path, mode, blob), skipping what the model cannot hold when asked.
fn git_tree(
    entries: &[RawTreeEntry],
    skip: bool,
    commit: &str,
    problems: &mut Vec<Problem>,
) -> BTreeMap<String, (FileMode, GitOid)> {
    let mut out = BTreeMap::new();
    for entry in entries {
        let Ok(path) = std::str::from_utf8(&entry.path) else {
            if !skip {
                problems.push(Problem {
                    commit: commit.into(),
                    path: None,
                    what: "a tree path is not valid UTF-8".into(),
                });
            }
            continue;
        };
        let Ok(mode) = git_file_mode(entry.mode) else {
            if !skip {
                problems.push(Problem {
                    commit: commit.into(),
                    path: Some(path.into()),
                    what: "a git mode has no representation".into(),
                });
            }
            continue;
        };
        out.insert(path.to_string(), (mode, entry.blob));
    }
    out
}

fn flatten(
    client: &mut Client,
    repo: &RepoId,
    root: TreeId,
) -> Result<BTreeMap<String, (FileMode, BlobId)>> {
    let mut out = BTreeMap::new();
    let mut stack = vec![(String::new(), root)];
    while let Some((prefix, id)) = stack.pop() {
        let Some(tree) = client.get_tree(repo, &id)? else {
            return Err(CliError::new(
                ErrorKind::NotFound,
                format!("a tree is missing from the server: {id}"),
            ));
        };
        for (name, entry) in tree.iter() {
            let path = if prefix.is_empty() {
                name.as_str().to_string()
            } else {
                format!("{prefix}/{}", name.as_str())
            };
            match entry {
                TreeEntry::File { blob, mode } => {
                    out.insert(path, (*mode, *blob));
                }
                TreeEntry::Dir(id) => stack.push((path, *id)),
            }
        }
    }
    Ok(out)
}

fn compare_diffs(
    commit: &str,
    git_changes: &[graftwood_git::RawChange],
    server_changes: &[DiffEntry],
    skip: bool,
    problems: &mut Vec<Problem>,
) {
    let mut expected = BTreeMap::new();
    for change in git_changes {
        match change {
            graftwood_git::RawChange::Upsert { path, mode, .. } => {
                match std::str::from_utf8(path) {
                    Ok(path) => match git_file_mode(*mode) {
                        Ok(mode) => {
                            expected.insert(path.to_string(), ("upsert", Some(mode)));
                        }
                        Err(_) if skip => {}
                        Err(_) => {
                            problems.push(Problem {
                                commit: commit.into(),
                                path: Some(path.into()),
                                what: "an unrepresentable mode".into(),
                            });
                        }
                    },
                    Err(_) if skip => {}
                    Err(_) => problems.push(Problem {
                        commit: commit.into(),
                        path: None,
                        what: "a changed path is not valid UTF-8".into(),
                    }),
                }
            }
            graftwood_git::RawChange::Delete { path } => match std::str::from_utf8(path) {
                Ok(path) => {
                    expected.insert(path.to_string(), ("delete", None));
                }
                Err(_) if skip => {}
                Err(_) => problems.push(Problem {
                    commit: commit.into(),
                    path: None,
                    what: "a deleted path is not valid UTF-8".into(),
                }),
            },
        }
    }
    let mut actual = BTreeMap::new();
    for change in server_changes {
        match change {
            DiffEntry::Added { path, new } => {
                actual.insert(path.as_str().to_string(), ("upsert", Some(new.mode)));
            }
            DiffEntry::Removed { path, .. } => {
                actual.insert(path.as_str().to_string(), ("delete", None));
            }
            DiffEntry::Modified { path, new, .. } => {
                actual.insert(path.as_str().to_string(), ("upsert", Some(new.mode)));
            }
        }
    }
    if expected != actual {
        problems.push(Problem {
            commit: commit.into(),
            path: None,
            what: "the changeset diff differs from git".into(),
        });
    }
}

#[allow(clippy::too_many_arguments)]
fn compare_trees(
    commit: &str,
    git_tree: &BTreeMap<String, (FileMode, GitOid)>,
    server_tree: &BTreeMap<String, (FileMode, BlobId)>,
    content: usize,
    blobs: &mut BlobReader,
    client: &mut Client,
    repo: &RepoId,
    checked: &mut u64,
    problems: &mut Vec<Problem>,
) -> Result<()> {
    if git_tree.keys().ne(server_tree.keys()) {
        problems.push(Problem {
            commit: commit.into(),
            path: None,
            what: "the trees list different paths".into(),
        });
        return Ok(());
    }
    for (path, (git_mode, git_blob)) in git_tree {
        let Some((server_mode, server_blob)) = server_tree.get(path) else {
            continue;
        };
        if git_mode != server_mode {
            problems.push(Problem {
                commit: commit.into(),
                path: Some(path.clone()),
                what: "the file mode differs".into(),
            });
        }
        let _ = (git_blob, server_blob);
    }
    for (path, (_, git_blob)) in git_tree.iter().take(content) {
        let Some((_, server_blob)) = server_tree.get(path) else {
            continue;
        };
        let fetched = blobs.fetch(git_blob).map_err(CliError::from)?;
        let Some(server_content) = client.get_blob(repo, server_blob)? else {
            problems.push(Problem {
                commit: commit.into(),
                path: Some(path.clone()),
                what: "the blob is missing from the server".into(),
            });
            continue;
        };
        if BlobId::of(&server_content) != fetched.id {
            problems.push(Problem {
                commit: commit.into(),
                path: Some(path.clone()),
                what: "the content differs".into(),
            });
        }
        *checked += 1;
    }
    Ok(())
}
