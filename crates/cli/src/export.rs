//! Writing graftwood history to git (tasks 10.14 to 10.20).

use std::collections::{HashMap, HashSet};

use graftwood_client::Client;
use graftwood_core::{Change, Changeset, ChangesetId, FileMode, RepoId};
use graftwood_git::{ExportChange, FastImport};
use graftwood_proto::{DiffEntry, HistoryMode};
use serde_json::json;

use crate::ctx::Ctx;
use crate::report::{CliError, ErrorKind, Report};

type Result<T> = std::result::Result<T, CliError>;

enum OwnedChange {
    Modify {
        path: String,
        mode: FileMode,
        content: Vec<u8>,
    },
    Delete {
        path: String,
    },
}

pub fn export_cmd(
    ctx: &Ctx,
    path: &std::path::Path,
    only_ref: Option<String>,
    init: bool,
) -> Result<Report> {
    let config = ctx.config(None)?;
    let repo = config.require_repo()?.clone();
    let mut client = ctx.connect(&config)?;
    if !client.can_read_all(&repo)? {
        return Err(CliError::new(
            ErrorKind::Unauthorized,
            format!("export needs read access to every path in {repo}"),
        )
        .next("use a token whose policy grants read on the whole repository"));
    }
    let dir = if path.is_absolute() {
        path.to_path_buf()
    } else {
        ctx.dir.join(path)
    };
    if init && !dir.join(".git").exists() {
        std::fs::create_dir_all(&dir)?;
        let status = std::process::Command::new("git")
            .arg("-C")
            .arg(&dir)
            .args(["init", "-q", "-b", "main"])
            .status()?;
        if !status.success() {
            return Err(CliError::new(
                ErrorKind::Failed,
                format!("could not initialise a git repository at {}", dir.display()),
            ));
        }
    }

    let refs = client.list_refs(&repo)?;
    let selected: Vec<_> = match only_ref {
        Some(name) => {
            let name = graftwood_core::RefName::new(&name)
                .map_err(|err| CliError::new(ErrorKind::Failed, err.to_string()))?;
            let Some(tip) = refs.iter().find(|(n, _)| *n == name).map(|(_, id)| *id) else {
                return Err(CliError::new(
                    ErrorKind::NotFound,
                    format!("the server has no ref {name}"),
                ));
            };
            vec![(name, tip)]
        }
        None => refs,
    };
    if selected.is_empty() {
        return Ok(Report::new(
            "export",
            "Nothing to export\n".into(),
            json!({"repo": repo.as_str(), "refs": [], "commits": 0}),
        ));
    }

    let marks = std::env::temp_dir().join(format!(
        "graftwood-export-{}-{}.marks",
        std::process::id(),
        selected.len()
    ));
    let mut stream = FastImport::open(&dir, &marks)?;
    let mut marks_of: HashMap<ChangesetId, u64> = HashMap::new();
    let mut next_mark = 1u64;
    let mut exported: Vec<(String, ChangesetId, u64)> = Vec::new();
    let mut total = 0u64;

    for (name, tip) in &selected {
        let history = read_all(&mut client, &repo, tip)?;
        let order = order(*tip, &history)?;

        // Continue from the branch's current tip when it came from this
        // history. A branch nobody exported yet is written from the root.
        let base_sha = git_branch(&dir, name.as_str())?;
        let base = match &base_sha {
            Some(sha) => {
                let oid = graftwood_core::GitOid::from_hex(sha)
                    .map_err(|err| CliError::new(ErrorKind::Failed, err.to_string()))?;
                let found = client.changesets_for_git(&repo, &[oid])?;
                match found[0] {
                    Some(changeset) => {
                        if !client.is_ancestor(&repo, &changeset, tip)? {
                            return Err(CliError::new(
                                ErrorKind::Failed,
                                format!(
                                    "{name} in the target repository is not part of this history"
                                ),
                            )
                            .next("export to a new branch, or move the git branch aside first"));
                        }
                        Some(changeset)
                    }
                    None => {
                        return Err(CliError::new(
                            ErrorKind::Failed,
                            format!(
                                "{name} in the target repository did not come from this history"
                            ),
                        )
                        .next("export to a new branch, or clear that git branch first"));
                    }
                }
            }
            None => None,
        };
        let mut done = HashSet::new();
        if let Some(base) = base {
            collect_ancestors(base, &history, &mut done);
        }

        let mut last = None;
        for id in order {
            if done.contains(&id) {
                continue;
            }
            if let Some(mark) = marks_of.get(&id) {
                last = Some(*mark);
                continue;
            }
            let changeset = history.get(&id).expect("the history has every id");
            let owned = changes(&mut client, &repo, changeset)?;
            let changes: Vec<ExportChange<'_>> = owned
                .iter()
                .map(|change| match change {
                    OwnedChange::Modify {
                        path,
                        mode,
                        content,
                    } => ExportChange::Modify {
                        path,
                        mode: *mode,
                        content,
                    },
                    OwnedChange::Delete { path } => ExportChange::Delete { path },
                })
                .collect();
            let mut parents = Vec::new();
            for parent in changeset.parents() {
                if let Some(mark) = marks_of.get(parent) {
                    parents.push(format!(":{mark}"));
                } else if let Some(base_sha) = &base_sha
                    && base == Some(*parent)
                {
                    parents.push(base_sha.clone());
                } else {
                    let found = client.git_for_changesets(&repo, &[*parent])?;
                    let sha = found[0]
                        .iter()
                        .map(|oid| oid.to_hex())
                        .find(|sha| git_has_commit(&dir, sha))
                        .ok_or_else(|| {
                            CliError::new(
                                ErrorKind::Failed,
                                format!("{name} has a parent that is not in the target repository"),
                            )
                            .next("export the refs that contain it first, or export from the root")
                        })?;
                    parents.push(sha);
                }
            }
            let from = parents.first().map(String::as_str);
            let merges = if parents.len() > 1 {
                &parents[1..]
            } else {
                &[]
            };
            let mark = next_mark;
            next_mark += 1;
            stream.commit(
                mark,
                name.as_str(),
                from,
                merges,
                changeset.author(),
                changeset.message(),
                changeset.timestamp_secs(),
                &changes,
            )?;
            marks_of.insert(id, mark);
            last = Some(mark);
            total += 1;
        }
        if let Some(last) = last {
            stream.reset(name.as_str(), last)?;
            exported.push((name.as_str().to_string(), *tip, last));
        }
    }

    let marks = stream.finish()?;
    let by_mark: HashMap<u64, graftwood_core::GitOid> = marks.into_iter().collect();
    let mut refs_json = Vec::new();
    for (name, tip, mark) in &exported {
        let oid = by_mark.get(mark).copied().ok_or_else(|| {
            CliError::new(
                ErrorKind::Failed,
                "git fast-import did not report the exported commit",
            )
        })?;
        refs_json.push(json!({
            "name": name,
            "changeset": tip.to_hex(),
            "git": oid.to_hex(),
        }));
    }
    let pairs: Vec<_> = marks_of
        .iter()
        .filter_map(|(id, mark)| by_mark.get(mark).map(|oid| (*oid, *id)))
        .collect();
    for chunk in pairs.chunks(500) {
        client.record_git_commits(&repo, chunk)?;
    }

    let human = format!(
        "Exported {total} commits to {}: {} refs\n",
        dir.display(),
        exported.len()
    );
    Ok(Report::new(
        "export",
        human,
        json!({
            "repo": repo.as_str(),
            "commits": total,
            "refs": refs_json,
        }),
    ))
}

fn git_branch(dir: &std::path::Path, name: &str) -> Result<Option<String>> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "rev-parse",
            "--verify",
            "--quiet",
            &format!("refs/heads/{name}"),
        ])
        .output()?;
    if !output.status.success() {
        return Ok(None);
    }
    let sha = String::from_utf8_lossy(&output.stdout).trim().to_string();
    Ok(if sha.is_empty() { None } else { Some(sha) })
}

fn git_has_commit(dir: &std::path::Path, sha: &str) -> bool {
    std::process::Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(["cat-file", "-e", &format!("{sha}^{{commit}}")])
        .status()
        .is_ok_and(|status| status.success())
}

fn collect_ancestors(
    id: ChangesetId,
    history: &HashMap<ChangesetId, Changeset>,
    out: &mut HashSet<ChangesetId>,
) {
    if !out.insert(id) {
        return;
    }
    if let Some(changeset) = history.get(&id) {
        for parent in changeset.parents() {
            collect_ancestors(*parent, history, out);
        }
    }
}

/// Every changeset reachable from `tip`.
fn read_all(
    client: &mut Client,
    repo: &RepoId,
    tip: &ChangesetId,
) -> Result<HashMap<ChangesetId, Changeset>> {
    let mut out = HashMap::new();
    let mut cursor = None;
    loop {
        let page = client.history(repo, tip, HistoryMode::All, cursor, 1000)?;
        for entry in page.entries {
            out.insert(entry.id, entry.changeset);
        }
        match page.next {
            Some(next) => cursor = Some(next),
            None => break,
        }
    }
    Ok(out)
}

/// Parents before children, depth first from `start`.
fn order(
    start: ChangesetId,
    history: &HashMap<ChangesetId, Changeset>,
) -> Result<Vec<ChangesetId>> {
    fn visit(
        id: ChangesetId,
        history: &HashMap<ChangesetId, Changeset>,
        seen: &mut HashSet<ChangesetId>,
        out: &mut Vec<ChangesetId>,
    ) -> Result<()> {
        if !seen.insert(id) {
            return Ok(());
        }
        let changeset = history.get(&id).ok_or_else(|| {
            CliError::new(
                ErrorKind::Failed,
                format!("history is missing changeset {id}"),
            )
        })?;
        for parent in changeset.parents() {
            visit(*parent, history, seen, out)?;
        }
        out.push(id);
        Ok(())
    }
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    visit(start, history, &mut seen, &mut out)?;
    Ok(out)
}

fn changes(client: &mut Client, repo: &RepoId, changeset: &Changeset) -> Result<Vec<OwnedChange>> {
    if changeset.parents().is_empty() {
        owned_from_changes(client, repo, changeset.changes())
    } else {
        let entries = client.diff_changesets(repo, &changeset.parents()[0], &changeset.id())?;
        owned_from_diff(client, repo, entries)
    }
}

fn owned_from_changes(
    client: &mut Client,
    repo: &RepoId,
    changes: &[Change],
) -> Result<Vec<OwnedChange>> {
    let mut out = Vec::new();
    for change in changes {
        match change {
            Change::Upsert { path, blob, mode } => out.push(OwnedChange::Modify {
                path: path.as_str().to_string(),
                mode: *mode,
                content: read_blob(client, repo, blob)?,
            }),
            Change::Delete { path } => out.push(OwnedChange::Delete {
                path: path.as_str().to_string(),
            }),
        }
    }
    Ok(out)
}

fn owned_from_diff(
    client: &mut Client,
    repo: &RepoId,
    entries: Vec<DiffEntry>,
) -> Result<Vec<OwnedChange>> {
    let mut out = Vec::new();
    for entry in entries {
        match entry {
            DiffEntry::Added { path, new } => out.push(OwnedChange::Modify {
                path: path.as_str().to_string(),
                mode: new.mode,
                content: read_blob(client, repo, &new.blob)?,
            }),
            DiffEntry::Modified { path, new, .. } => out.push(OwnedChange::Modify {
                path: path.as_str().to_string(),
                mode: new.mode,
                content: read_blob(client, repo, &new.blob)?,
            }),
            DiffEntry::Removed { path, .. } => out.push(OwnedChange::Delete {
                path: path.as_str().to_string(),
            }),
        }
    }
    Ok(out)
}

fn read_blob(client: &mut Client, repo: &RepoId, blob: &graftwood_core::BlobId) -> Result<Vec<u8>> {
    client.get_blob(repo, blob)?.ok_or_else(|| {
        CliError::new(
            ErrorKind::Failed,
            format!("the server is missing blob {blob}"),
        )
    })
}
