//! The commands.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use graftwood_client::Client;
use graftwood_client::fetch::Remote;
use graftwood_client::parallel::{FETCH_THREADS, RetryPolicy, SharedFetcher};
use graftwood_client::workcopy::{
    CommitSpec, ConflictKind, Resolution, SparseSelector, WorkChange, WorkingCopy, checkout,
    normalize_sparse,
};
use graftwood_core::linediff::split_lines;
use graftwood_core::{BlobId, ChangesetId, RefName, RepoId, RepoPath, TreeEntry};
use graftwood_proto::{
    FileBlame, HistoryMode, LandOutcome, RebaseOutcome, RevertOutcome, RevertRequest,
};
use serde_json::{Value, json};

use crate::ctx::Ctx;
use crate::report::{CliError, EXIT_CONFLICTS, ErrorKind, Report};
use crate::timefmt::iso8601;
use crate::udiff;

type Result<T> = std::result::Result<T, CliError>;

fn short(id: &ChangesetId) -> String {
    id.to_hex()[..12].to_owned()
}

fn first_line(text: &str) -> &str {
    text.lines().next().unwrap_or("")
}

fn now_secs() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

/// A revision: `@` (the working copy's base), a full changeset ID, or a ref.
pub fn resolve_rev(
    client: &mut Client,
    repo: &RepoId,
    wc: Option<&WorkingCopy>,
    text: &str,
) -> Result<ChangesetId> {
    if matches!(text, "@" | "HEAD" | "base") {
        let wc = wc.ok_or_else(|| {
            CliError::new(
                ErrorKind::WorkingCopy,
                format!("{text} means the working copy's base, but this is not a working copy"),
            )
        })?;
        return wc.base()?.ok_or_else(|| {
            CliError::new(ErrorKind::WorkingCopy, "this working copy has no base yet")
        });
    }
    if text.len() == 64
        && let Ok(id) = ChangesetId::from_hex(text)
    {
        return match client.get_changeset(repo, &id)? {
            Some(_) => Ok(id),
            None => Err(CliError::new(
                ErrorKind::NotFound,
                format!("there is no changeset {text}"),
            )),
        };
    }
    let name = RefName::new(text).map_err(|_| {
        CliError::usage(format!(
            "{text:?} is not a revision: use a ref name such as main, a full changeset ID, or @"
        ))
    })?;
    client.get_ref(repo, &name)?.ok_or_else(|| {
        CliError::new(ErrorKind::NotFound, format!("there is no ref {text}"))
            .next("`gw refs` lists the refs")
    })
}

fn main_ref() -> RefName {
    RefName::new("main").expect("a valid name")
}

fn path_arg(text: &str) -> Result<RepoPath> {
    RepoPath::new(text.trim_matches('/'))
        .map_err(|e| CliError::usage(format!("{text:?} is not a path in the repository: {e}")))
}

// ---------------------------------------------------------------------------

pub fn checkout_cmd(
    ctx: &Ctx,
    rev: &str,
    dir: Option<PathBuf>,
    sparse: Vec<String>,
) -> Result<Report> {
    let config = ctx.config(None)?;
    let repo = config.require_repo()?.clone();
    let server = config.require_server()?.to_string();
    let mut client = ctx.connect(&config)?;
    let id = resolve_rev(&mut client, &repo, None, rev)?;
    let target = match dir {
        Some(d) if d.is_absolute() => d,
        Some(d) => ctx.dir.join(d),
        None => ctx.dir.join(repo.as_str()),
    };
    let cache = Arc::new(ctx.cache(&config)?);

    // Fetch over several connections first, so the checkout itself reads
    // from the cache.
    let dirs = normalize_sparse(&sparse)?;
    let selector = SparseSelector::new(dirs.clone());
    let factory_config = config.clone();
    let fetcher = SharedFetcher::new(
        move || {
            factory_config
                .reader()
                .map_err(|e| graftwood_client::ClientError::Protocol(e.0))
        },
        Arc::clone(&cache),
        repo.clone(),
        FETCH_THREADS,
        RetryPolicy::default(),
    );
    let files = fetcher.fetch_changeset(&id, &selector, FETCH_THREADS)?;
    let report = fetcher.report();

    let mut reader = ctx.reader(&config)?;
    let mut remote = Remote::new(&mut reader, &cache, repo.clone());
    let wc = checkout(&target, &repo, Some(&server), &mut remote, &id, &dirs)?;
    Ok(Report::new(
        "checkout",
        format!(
            "checked out {} files at {} into {}",
            files.len(),
            short(&id),
            wc.root().display()
        ),
        json!({
            "directory": wc.root(),
            "base": id.to_hex(),
            "files": files.len(),
            "sparse": dirs,
            "fetched": { "trees": report.trees_fetched, "blobs": report.blobs_fetched, "bytes": report.bytes_fetched },
        }),
    ))
}

pub fn status_cmd(ctx: &Ctx) -> Result<Report> {
    let wc = ctx.working_copy()?;
    let status = wc.status()?;
    let conflicts = wc.conflict_records()?;
    let label = |c: &WorkChange| match c {
        WorkChange::Modified { .. } => "modified",
        WorkChange::Added { .. } => "added",
        WorkChange::Deleted { .. } => "deleted",
    };
    let mut human = String::new();
    match status.base {
        Some(base) => human.push_str(&format!("based on {}\n", short(&base))),
        None => human.push_str("no base yet (the checkout did not finish)\n"),
    }
    if !conflicts.is_empty() {
        human.push_str("conflicts:\n");
        for c in &conflicts {
            human.push_str(&format!("  {} ({})\n", c.path, conflict_name(c.kind)));
        }
    }
    for c in &status.changes {
        let letter = match c {
            WorkChange::Modified { .. } => 'M',
            WorkChange::Added { .. } => 'A',
            WorkChange::Deleted { .. } => 'D',
        };
        human.push_str(&format!("{letter} {}\n", c.path()));
    }
    if status.changes.is_empty() && conflicts.is_empty() {
        human.push_str("nothing changed\n");
    }
    for s in &status.skipped {
        human.push_str(&format!("skipped (not a file): {s}\n"));
    }
    Ok(Report::new(
        "status",
        human,
        json!({
            "base": status.base.map(|b| b.to_hex()),
            "clean": status.changes.is_empty() && conflicts.is_empty(),
            "changes": status.changes.iter().map(|c| json!({"path": c.path(), "status": label(c)})).collect::<Vec<_>>(),
            "conflicts": conflicts.iter().map(|c| json!({"path": c.path, "kind": conflict_name(c.kind)})).collect::<Vec<_>>(),
            "skipped": status.skipped,
        }),
    ))
}

fn conflict_name(kind: ConflictKind) -> &'static str {
    match kind {
        ConflictKind::BothModified => "both modified",
        ConflictKind::ModifiedHere => "modified here, deleted there",
        ConflictKind::DeletedHere => "deleted here, modified there",
        ConflictKind::BothAdded => "both added",
        ConflictKind::NotText => "changed on both sides, not text",
    }
}

pub fn restore_cmd(ctx: &Ctx, paths: Vec<String>) -> Result<Report> {
    let mut wc = ctx.working_copy()?;
    let config = ctx.config(Some(&wc))?;
    let repo = wc.repo()?;
    let cache = ctx.cache(&config)?;
    // Most restores are served from the cache and never need the server.
    let mut client = ctx.reader(&config).ok();
    let restored = match client.as_mut() {
        Some(client) => {
            let mut remote = Remote::new(client, &cache, repo);
            wc.restore(&mut remote, &paths)?
        }
        None => {
            let mut offline = OfflineSource;
            let mut remote = Remote::new(&mut offline, &cache, repo);
            wc.restore(&mut remote, &paths)?
        }
    };
    Ok(Report::new(
        "restore",
        restored
            .iter()
            .map(|p| format!("restored {p}\n"))
            .collect::<String>()
            + if restored.is_empty() {
                "nothing to restore\n"
            } else {
                ""
            },
        json!({"restored": restored}),
    ))
}

/// A source with nothing in it, for work that should need only the cache.
struct OfflineSource;

impl graftwood_client::fetch::ObjectSource for OfflineSource {
    fn root_tree(
        &mut self,
        _: &RepoId,
        _: &ChangesetId,
    ) -> std::result::Result<Option<graftwood_core::TreeId>, graftwood_client::ClientError> {
        Err(graftwood_client::ClientError::Closed)
    }

    fn tree(
        &mut self,
        _: &RepoId,
        _: &graftwood_core::TreeId,
    ) -> std::result::Result<Option<graftwood_core::Tree>, graftwood_client::ClientError> {
        Err(graftwood_client::ClientError::Closed)
    }

    fn blob(
        &mut self,
        _: &RepoId,
        _: &BlobId,
    ) -> std::result::Result<Option<(Vec<u8>, graftwood_core::Blob)>, graftwood_client::ClientError>
    {
        Err(graftwood_client::ClientError::Closed)
    }
}

pub fn diff_cmd(ctx: &Ctx, paths: Vec<String>) -> Result<Report> {
    let wc = ctx.working_copy()?;
    let config = ctx.config(Some(&wc))?;
    let cache = ctx.cache(&config)?;
    let repo = wc.repo()?;
    let tracked: HashMap<String, BlobId> = wc
        .tracked()?
        .into_iter()
        .map(|t| (t.path, t.blob))
        .collect();
    let mut client: Option<graftwood_client::tiers::Fallback<Client>> = None;

    let mut base_content = |path: &str| -> Result<Vec<u8>> {
        let blob = tracked
            .get(path)
            .copied()
            .ok_or_else(|| CliError::new(ErrorKind::Failed, format!("{path} is not tracked")))?;
        if let Some(b) = cache.get_blob(&blob) {
            return Ok(b.into_content());
        }
        if client.is_none() {
            client = Some(ctx.reader(&config)?);
        }
        let mut remote = Remote::new(client.as_mut().expect("just set"), &cache, repo.clone());
        Ok(remote.blob(&blob)?.into_content())
    };

    let selected = |p: &str| {
        paths.is_empty()
            || paths.iter().any(|s| {
                p == s.trim_matches('/') || p.starts_with(&format!("{}/", s.trim_matches('/')))
            })
    };
    let mut text = String::new();
    let mut entries = Vec::new();
    for change in wc.status()?.changes.iter().filter(|c| selected(c.path())) {
        let path = change.path();
        let (old, new, kind) = match change {
            WorkChange::Modified { .. } => {
                (base_content(path)?, read_local(&wc, path)?, "modified")
            }
            WorkChange::Added { .. } => (Vec::new(), read_local(&wc, path)?, "added"),
            WorkChange::Deleted { .. } => (base_content(path)?, Vec::new(), "deleted"),
        };
        let (old_name, new_name) = match kind {
            "added" => ("/dev/null".to_owned(), format!("b/{path}")),
            "deleted" => (format!("a/{path}"), "/dev/null".to_owned()),
            _ => (format!("a/{path}"), format!("b/{path}")),
        };
        if let Some(d) = udiff::unified(&old_name, &new_name, &old, &new) {
            text.push_str(&d);
            entries.push(json!({"path": path, "status": kind, "diff": d}));
        }
    }
    Ok(Report::new("diff", text, json!({ "files": entries })))
}

fn read_local(wc: &WorkingCopy, path: &str) -> Result<Vec<u8>> {
    let abs = wc.root().join(path);
    let meta = std::fs::symlink_metadata(&abs)?;
    if meta.file_type().is_symlink() {
        use std::os::unix::ffi::OsStrExt;
        Ok(std::fs::read_link(&abs)?.as_os_str().as_bytes().to_vec())
    } else {
        Ok(std::fs::read(&abs)?)
    }
}

pub fn log_cmd(ctx: &Ctx, rev: &str, path: Option<String>, limit: usize) -> Result<Report> {
    let wc = ctx.working_copy().ok();
    let config = ctx.config(wc.as_ref())?;
    let repo = config.require_repo()?.clone();
    let mut client = ctx.connect(&config)?;
    let start = resolve_rev(&mut client, &repo, wc.as_ref(), rev)?;
    let limit = limit.max(1) as u64;

    let mut entries: Vec<(ChangesetId, graftwood_core::Changeset)> = Vec::new();
    match &path {
        Some(p) => {
            let p = path_arg(p)?;
            let mut cursor = None;
            while (entries.len() as u64) < limit {
                let page =
                    client.path_history(&repo, &start, &p, cursor, limit - entries.len() as u64)?;
                entries.extend(page.entries.into_iter().map(|e| (e.id, e.changeset)));
                match page.next {
                    Some(next) => cursor = Some(next),
                    None => break,
                }
            }
        }
        None => {
            let page = client.history(&repo, &start, HistoryMode::FirstParent, None, limit)?;
            entries.extend(page.entries.into_iter().map(|e| (e.id, e.changeset)));
        }
    }
    let mut human = String::new();
    for (id, cs) in &entries {
        human.push_str(&format!(
            "{} {} {}  {}\n",
            short(id),
            iso8601(cs.timestamp_secs()),
            cs.author(),
            first_line(cs.message())
        ));
    }
    Ok(Report::new(
        "log",
        human,
        json!({
            "from": start.to_hex(),
            "path": path,
            "entries": entries.iter().map(|(id, cs)| json!({
                "id": id.to_hex(),
                "author": cs.author(),
                "message": cs.message(),
                "timestamp": cs.timestamp_secs(),
                "date": iso8601(cs.timestamp_secs()),
                "parents": cs.parents().iter().map(ChangesetId::to_hex).collect::<Vec<_>>(),
            })).collect::<Vec<_>>(),
        }),
    ))
}

/// The blob of the file at `path` in the tree of `changeset`.
fn file_blob_at<S: graftwood_client::fetch::ObjectSource>(
    remote: &mut Remote<'_, S>,
    changeset: &ChangesetId,
    path: &RepoPath,
) -> Result<Option<BlobId>> {
    let mut tree = remote.root_tree(changeset)?;
    let mut parts = path.components().peekable();
    while let Some(part) = parts.next() {
        let loaded = remote.tree(&tree)?;
        match loaded.get(part) {
            Some(TreeEntry::Dir(sub)) if parts.peek().is_some() => tree = *sub,
            Some(TreeEntry::File { blob, .. }) if parts.peek().is_none() => return Ok(Some(*blob)),
            _ => return Ok(None),
        }
    }
    Ok(None)
}

/// Both revisions of a comparison, without any working copy.
fn resolve_pair(
    ctx: &Ctx,
    a: &str,
    b: &str,
) -> Result<(
    graftwood_client::config::ClientConfig,
    RepoId,
    Client,
    ChangesetId,
    ChangesetId,
)> {
    let wc = ctx.working_copy().ok();
    let config = ctx.config(wc.as_ref())?;
    let repo = config.require_repo()?.clone();
    let mut client = ctx.connect(&config)?;
    let first = resolve_rev(&mut client, &repo, wc.as_ref(), a)?;
    let second = resolve_rev(&mut client, &repo, wc.as_ref(), b)?;
    Ok((config, repo, client, first, second))
}

pub fn compare_cmd(ctx: &Ctx, base: &str, head: &str, patch: bool) -> Result<Report> {
    let (config, repo, mut client, base_id, head_id) = resolve_pair(ctx, base, head)?;
    let diff = client.diff_against_merge_base(&repo, &base_id, &head_id)?;
    let mut remote_and_cache = None;
    if patch && !diff.entries.is_empty() {
        let cache = ctx.cache(&config)?;
        remote_and_cache = Some((ctx.reader(&config)?, cache));
    }
    let mut human = format!(
        "{} against {}{}\n",
        short(&head_id),
        match &diff.base {
            Some(b) => format!("merge base {}", short(b)),
            None => "nothing (the histories are unrelated)".to_owned(),
        },
        if diff.entries.is_empty() {
            ": no changes"
        } else {
            ""
        }
    );
    let mut files = Vec::new();
    let mut text = String::new();
    for entry in &diff.entries {
        let (letter, status, old, new) = match entry {
            graftwood_proto::DiffEntry::Added { new, .. } => ('A', "added", None, Some(new)),
            graftwood_proto::DiffEntry::Removed { old, .. } => ('D', "deleted", Some(old), None),
            graftwood_proto::DiffEntry::Modified { old, new, .. } => {
                ('M', "modified", Some(old), Some(new))
            }
        };
        let path = entry.path().as_str();
        human.push_str(&format!("{letter} {path}\n"));
        let mut item = json!({
            "path": path,
            "status": status,
            "old_blob": old.map(|f| f.blob.to_hex()),
            "new_blob": new.map(|f| f.blob.to_hex()),
        });
        if let Some((reader, cache)) = remote_and_cache.as_mut() {
            let mut remote = Remote::new(reader, cache, repo.clone());
            let mut content = |f: Option<&graftwood_proto::FileEntry>| -> Result<Vec<u8>> {
                match f {
                    Some(f) => Ok(remote.blob(&f.blob)?.into_content()),
                    None => Ok(Vec::new()),
                }
            };
            let (before, after) = (content(old)?, content(new)?);
            let (old_name, new_name) = match status {
                "added" => ("/dev/null".to_owned(), format!("b/{path}")),
                "deleted" => (format!("a/{path}"), "/dev/null".to_owned()),
                _ => (format!("a/{path}"), format!("b/{path}")),
            };
            if let Some(d) = udiff::unified(&old_name, &new_name, &before, &after) {
                text.push_str(&d);
                item["diff"] = json!(d);
            }
        }
        files.push(item);
    }
    human.push_str(&text);
    Ok(Report::new(
        "compare",
        human,
        json!({
            "base": base_id.to_hex(),
            "head": head_id.to_hex(),
            "merge_base": diff.base.map(|b| b.to_hex()),
            "files": files,
        }),
    ))
}

pub fn merge_base_cmd(ctx: &Ctx, a: &str, b: &str) -> Result<Report> {
    let (_, repo, mut client, first, second) = resolve_pair(ctx, a, b)?;
    let bases = client.merge_bases(&repo, &first, &second)?;
    let human = if bases.is_empty() {
        "no common ancestor\n".to_owned()
    } else {
        bases.iter().map(|b| format!("{}\n", b.to_hex())).collect()
    };
    Ok(Report::new(
        "merge-base",
        human,
        json!({
            "a": first.to_hex(),
            "b": second.to_hex(),
            "bases": bases.iter().map(ChangesetId::to_hex).collect::<Vec<_>>(),
        }),
    ))
}

pub fn is_ancestor_cmd(ctx: &Ctx, ancestor: &str, descendant: &str) -> Result<Report> {
    let (_, repo, mut client, a, d) = resolve_pair(ctx, ancestor, descendant)?;
    let yes = client.is_ancestor(&repo, &a, &d)?;
    Ok(Report::new(
        "is-ancestor",
        format!("{}\n", if yes { "yes" } else { "no" }),
        json!({ "ancestor": a.to_hex(), "descendant": d.to_hex(), "is_ancestor": yes }),
    ))
}

pub fn search_cmd(
    ctx: &Ctx,
    pattern: &str,
    rev: &str,
    ignore_case: bool,
    limit: usize,
) -> Result<Report> {
    let wc = ctx.working_copy().ok();
    let config = ctx.config(wc.as_ref())?;
    let repo = config.require_repo()?.clone();
    let mut client = ctx.connect(&config)?;
    let at = resolve_rev(&mut client, &repo, wc.as_ref(), rev)?;
    let limit = limit.max(1);
    let mut found = Vec::new();
    let mut cursor = None;
    let mut more = false;
    loop {
        let want = (limit - found.len()) as u64;
        let page = client.search_paths(&repo, &at, pattern, ignore_case, cursor, want)?;
        found.extend(page.files);
        match page.next {
            Some(next) if found.len() < limit => cursor = Some(next),
            Some(_) => {
                more = true;
                break;
            }
            None => break,
        }
    }
    let human: String = found
        .iter()
        .map(|(p, _)| format!("{}\n", p.as_str()))
        .collect();
    Ok(Report::new(
        "search",
        human,
        json!({
            "at": at.to_hex(),
            "pattern": pattern,
            "files": found.iter().map(|(p, f)| json!({"path": p.as_str(), "blob": f.blob.to_hex()})).collect::<Vec<_>>(),
            "more": more,
        }),
    ))
}

pub fn blame_cmd(ctx: &Ctx, path: &str, rev: &str) -> Result<Report> {
    let wc = ctx.working_copy().ok();
    let config = ctx.config(wc.as_ref())?;
    let repo = config.require_repo()?.clone();
    let mut client = ctx.connect(&config)?;
    let id = resolve_rev(&mut client, &repo, wc.as_ref(), rev)?;
    let rp = path_arg(path)?;
    let blame = client.blame(&repo, &id, &rp)?.ok_or_else(|| {
        CliError::new(
            ErrorKind::NotFound,
            format!("there is no file {path} at {}", short(&id)),
        )
    })?;
    let runs = match blame {
        FileBlame::Lines(runs) => runs,
        FileBlame::TooLarge => {
            return Err(CliError::new(
                ErrorKind::Failed,
                format!("{path} is too large to blame"),
            ));
        }
        FileBlame::Binary => {
            return Err(CliError::new(
                ErrorKind::Failed,
                format!("{path} is not text, so it has no line blame"),
            ));
        }
    };
    let cache = ctx.cache(&config)?;
    let mut reader = ctx.reader(&config)?;
    let mut remote = Remote::new(&mut reader, &cache, repo.clone());
    let blob = file_blob_at(&mut remote, &id, &rp)?.ok_or_else(|| {
        CliError::new(
            ErrorKind::NotFound,
            format!("there is no file {path} at {}", short(&id)),
        )
    })?;
    let content = remote.blob(&blob)?.into_content();
    let lines = split_lines(&content);

    let mut authors: HashMap<ChangesetId, String> = HashMap::new();
    for run in &runs {
        if let std::collections::hash_map::Entry::Vacant(slot) = authors.entry(run.origin) {
            let author = client
                .get_changeset(&repo, &run.origin)?
                .map(|c| c.author().to_owned())
                .unwrap_or_default();
            slot.insert(author);
        }
    }
    let mut human = String::new();
    let mut entries = Vec::new();
    let mut line_no = 0usize;
    for run in &runs {
        for k in 0..run.len as usize {
            let text = lines
                .get(line_no)
                .map(|l| String::from_utf8_lossy(l).into_owned())
                .unwrap_or_default();
            human.push_str(&format!(
                "{} {:<16} {:>5}: {}\n",
                short(&run.origin),
                authors[&run.origin].chars().take(16).collect::<String>(),
                line_no + 1,
                text
            ));
            entries.push(json!({
                "line": line_no + 1,
                "origin": run.origin.to_hex(),
                "origin_line": run.origin_line as usize + k + 1,
                "author": authors[&run.origin],
                "text": text,
            }));
            line_no += 1;
        }
    }
    Ok(Report::new(
        "blame",
        human,
        json!({ "path": path, "at": id.to_hex(), "lines": entries }),
    ))
}

pub fn commit_cmd(
    ctx: &Ctx,
    message: String,
    paths: Vec<String>,
    land: bool,
    allow_empty: bool,
) -> Result<Report> {
    let mut wc = ctx.working_copy()?;
    let config = ctx.config(Some(&wc))?;
    let repo = wc.repo()?;
    let mut client = ctx.connect(&config)?;
    let done = wc.commit(
        &mut client,
        &CommitSpec {
            message,
            author: config.author.clone(),
            paths: if paths.is_empty() { None } else { Some(paths) },
            allow_empty,
        },
    )?;
    let id = done.changeset.id;
    let mut human = format!("committed {} ({} files)\n", short(&id), done.changes.len());
    let mut data = json!({
        "changeset": id.to_hex(),
        "files": done.changes.iter().map(|c| c.path()).collect::<Vec<_>>(),
        "landed": Value::Null,
    });
    let mut exit = 0;
    if land {
        let outcome = client.land(&repo, &id, &main_ref())?;
        let (text, value, code) = describe_land(&outcome);
        human.push_str(&text);
        data["landed"] = value;
        exit = code;
    }
    Ok(Report::new("commit", human, data).with_exit(exit))
}

fn describe_land(outcome: &LandOutcome) -> (String, Value, u8) {
    match outcome {
        LandOutcome::Landed {
            tip,
            rebased,
            attempts,
        } => (
            format!(
                "landed on main as {} ({rebased} rebased, {attempts} attempts)\n",
                short(tip)
            ),
            json!({"result": "landed", "tip": tip.to_hex(), "rebased": rebased, "attempts": attempts}),
            0,
        ),
        LandOutcome::AlreadyLanded { head } => (
            format!("already part of main (main is {})\n", short(head)),
            json!({"result": "already_landed", "head": head.to_hex()}),
            0,
        ),
        LandOutcome::Conflicts { at, conflicts } => (
            format!(
                "not landed: {} conflicts at {}:\n{}",
                conflicts.len(),
                short(at),
                conflicts
                    .iter()
                    .map(|c| format!("  {}\n", c.path))
                    .collect::<String>()
            ),
            json!({"result": "conflicts", "at": at.to_hex(), "paths": conflicts.iter().map(|c| c.path.to_string()).collect::<Vec<_>>()}),
            EXIT_CONFLICTS,
        ),
        LandOutcome::Contended { attempts } => (
            format!("not landed: main kept moving ({attempts} attempts); try again\n"),
            json!({"result": "contended", "attempts": attempts}),
            ErrorKind::Unavailable.code(),
        ),
    }
}

pub fn land_cmd(ctx: &Ctx, rev: &str, target: &str) -> Result<Report> {
    let wc = ctx.working_copy().ok();
    let config = ctx.config(wc.as_ref())?;
    let repo = config.require_repo()?.clone();
    let mut client = ctx.connect(&config)?;
    let id = resolve_rev(&mut client, &repo, wc.as_ref(), rev)?;
    let name = RefName::new(target)
        .map_err(|e| CliError::usage(format!("{target:?} is not a ref name: {e}")))?;
    let outcome = client.land(&repo, &id, &name)?;
    let (text, value, code) = describe_land(&outcome);
    Ok(Report::new(
        "land",
        text,
        json!({"changeset": id.to_hex(), "target": target, "outcome": value}),
    )
    .with_exit(code))
}

pub fn update_cmd(ctx: &Ctx, rev: &str) -> Result<Report> {
    let mut wc = ctx.working_copy()?;
    let config = ctx.config(Some(&wc))?;
    let repo = wc.repo()?;
    let mut client = ctx.connect(&config)?;
    let target = resolve_rev(&mut client, &repo, Some(&wc), rev)?;
    let cache = ctx.cache(&config)?;
    update_to(&mut wc, &mut client, &cache, &target, "update")
}

fn update_to(
    wc: &mut WorkingCopy,
    client: &mut Client,
    cache: &graftwood_client::cache::DiskCache,
    target: &ChangesetId,
    command: &str,
) -> Result<Report> {
    let out = wc.update(client, cache, target)?;
    let mut human = format!("now at {} (was {})\n", short(&out.to), short(&out.from));
    human.push_str(&format!(
        "{} files updated, {} merged with local changes\n",
        out.applied.len(),
        out.merged.len()
    ));
    for c in &out.conflicts {
        human.push_str(&format!(
            "conflict: {} ({})\n",
            c.path,
            conflict_name(c.kind)
        ));
    }
    if !out.conflicts.is_empty() {
        human.push_str("resolve each with `gw resolve <path> --ours|--theirs|--done`\n");
    }
    let exit = if out.conflicts.is_empty() {
        0
    } else {
        EXIT_CONFLICTS
    };
    Ok(Report::new(
        command,
        human,
        json!({
            "from": out.from.to_hex(),
            "to": out.to.to_hex(),
            "updated": out.applied,
            "merged": out.merged,
            "conflicts": out.conflicts.iter().map(|c| json!({"path": c.path, "kind": conflict_name(c.kind)})).collect::<Vec<_>>(),
        }),
    )
    .with_exit(exit))
}

pub fn resolve_cmd(ctx: &Ctx, path: &str, how: Resolution) -> Result<Report> {
    let mut wc = ctx.working_copy()?;
    wc.resolve(path.trim_matches('/'), how)?;
    let left = wc.conflicted()?;
    Ok(Report::new(
        "resolve",
        format!("{path} resolved, {} conflicts left\n", left.len()),
        json!({"path": path, "remaining": left}),
    ))
}

pub fn rebase_cmd(ctx: &Ctx, onto: &str) -> Result<Report> {
    let mut wc = ctx.working_copy()?;
    let config = ctx.config(Some(&wc))?;
    let repo = wc.repo()?;
    let mut client = ctx.connect(&config)?;
    let base = wc.base()?.ok_or_else(|| {
        CliError::new(ErrorKind::WorkingCopy, "this working copy has no base yet")
    })?;
    let target = resolve_rev(&mut client, &repo, Some(&wc), onto)?;
    // A base that is already part of the target's history has nothing to
    // replay. (The server cannot rebase a root, so this also covers it.)
    if client.is_ancestor(&repo, &base, &target)? {
        return Ok(Report::new(
            "rebase",
            "nothing to rebase: the base is already part of that revision's history\n".into(),
            json!({"result": "nothing_to_do", "base": base.to_hex()}),
        ));
    }
    match client.rebase(&repo, &base, &target)? {
        RebaseOutcome::AlreadyBased | RebaseOutcome::AlreadyApplied => Ok(Report::new(
            "rebase",
            "nothing to rebase: the base is already on that revision or contained in it\n".into(),
            json!({"result": "nothing_to_do", "base": base.to_hex()}),
        )),
        RebaseOutcome::Rebased(created) => {
            let cache = ctx.cache(&config)?;
            let mut report = update_to(&mut wc, &mut client, &cache, &created.id, "rebase")?;
            report.data["rebased_from"] = json!(base.to_hex());
            Ok(report)
        }
        RebaseOutcome::Conflicts(conflicts) => Ok(Report::new(
            "rebase",
            format!(
                "cannot rebase: {} conflicts\n{}",
                conflicts.len(),
                conflicts.iter().map(|c| format!("  {}\n", c.path)).collect::<String>()
            ),
            json!({"result": "conflicts", "paths": conflicts.iter().map(|c| c.path.to_string()).collect::<Vec<_>>()}),
        )
        .with_exit(EXIT_CONFLICTS)),
    }
}

pub fn revert_cmd(ctx: &Ctx, rev: &str, onto: &str) -> Result<Report> {
    let wc = ctx.working_copy().ok();
    let config = ctx.config(wc.as_ref())?;
    let repo = config.require_repo()?.clone();
    let mut client = ctx.connect(&config)?;
    let target = resolve_rev(&mut client, &repo, wc.as_ref(), rev)?;
    let onto_id = resolve_rev(&mut client, &repo, wc.as_ref(), onto)?;
    let outcome = client.revert(
        &repo,
        RevertRequest {
            target,
            onto: onto_id,
            author: config.author.clone(),
            message: format!("Revert {}", short(&target)),
            timestamp_secs: now_secs(),
        },
    )?;
    match outcome {
        RevertOutcome::Reverted(created) => Ok(Report::new(
            "revert",
            format!("created {} undoing {}; `gw land {}` to land it\n", short(&created.id), short(&target), short(&created.id)),
            json!({"result": "reverted", "changeset": created.id.to_hex(), "undoes": target.to_hex()}),
        )),
        RevertOutcome::NothingToRevert => Ok(Report::new(
            "revert",
            "nothing to revert: the changes are not there any more\n".into(),
            json!({"result": "nothing_to_revert"}),
        )),
        RevertOutcome::Conflicts(conflicts) => Ok(Report::new(
            "revert",
            format!("cannot revert: {} conflicts\n", conflicts.len()),
            json!({"result": "conflicts", "paths": conflicts.iter().map(|c| c.path.to_string()).collect::<Vec<_>>()}),
        )
        .with_exit(EXIT_CONFLICTS)),
    }
}

pub fn refs_cmd(ctx: &Ctx) -> Result<Report> {
    let wc = ctx.working_copy().ok();
    let config = ctx.config(wc.as_ref())?;
    let repo = config.require_repo()?.clone();
    let mut client = ctx.connect(&config)?;
    let refs = client.list_refs(&repo)?;
    let human: String = refs
        .iter()
        .map(|(n, id)| format!("{} {}\n", short(id), n))
        .collect();
    Ok(Report::new(
        "refs",
        human,
        json!({"refs": refs.iter().map(|(n, id)| json!({"name": n.as_str(), "id": id.to_hex()})).collect::<Vec<_>>()}),
    ))
}

pub fn sparse_cmd(ctx: &Ctx, action: &str, dirs: Vec<String>) -> Result<Report> {
    let mut wc = ctx.working_copy()?;
    if action == "list" {
        let current = wc.sparse()?;
        let human = if current.is_empty() {
            "everything (not sparse)\n".to_owned()
        } else {
            current.iter().map(|d| format!("{d}\n")).collect()
        };
        return Ok(Report::new(
            "sparse",
            human,
            json!({"directories": current}),
        ));
    }
    let config = ctx.config(Some(&wc))?;
    let repo = wc.repo()?;
    let cache = ctx.cache(&config)?;
    let new_set = match action {
        "set" => dirs,
        "add" => {
            let mut all = wc.sparse()?;
            all.extend(dirs);
            all
        }
        other => return Err(CliError::usage(format!("unknown sparse action {other:?}"))),
    };
    let mut reader = ctx.reader(&config)?;
    let mut remote = Remote::new(&mut reader, &cache, repo);
    let change = wc.set_sparse_dirs(&mut remote, &new_set, false)?;
    Ok(Report::new(
        "sparse",
        format!("{} files added, {} removed\n", change.added, change.removed),
        json!({"directories": wc.sparse()?, "added": change.added, "removed": change.removed}),
    ))
}

/// Serve a read-only virtual checkout of `rev` over NFS until stopped. The
/// report (with the commands that mount it) is handed to `announce` as soon
/// as the server is listening.
pub fn mount_cmd(
    ctx: &Ctx,
    rev: &str,
    bind: &str,
    port: u16,
    announce: &dyn Fn(&Report),
) -> Result<()> {
    use nfsserve::tcp::{NFSTcp, NFSTcpListener};

    let wc = ctx.working_copy().ok();
    let config = ctx.config(wc.as_ref())?;
    let repo = config.require_repo()?.clone();
    let mut client = ctx.connect(&config)?;
    let id = resolve_rev(&mut client, &repo, wc.as_ref(), rev)?;
    let when = client
        .get_changeset(&repo, &id)?
        .map_or(0, |c| c.timestamp_secs());
    let cache = Arc::new(ctx.cache(&config)?);
    let tree = graftwood_client::virtualfs::VirtualTree::open(
        ctx.reader(&config)?,
        cache,
        repo,
        &id,
        when,
    )?;

    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .map_err(|e| {
            CliError::new(
                ErrorKind::Failed,
                format!("cannot start the NFS server: {e}"),
            )
        })?;
    runtime.block_on(async {
        let listener = NFSTcpListener::bind(&format!("{bind}:{port}"), crate::nfs::View::new(tree))
            .await
            .map_err(|e| CliError::new(ErrorKind::Failed, format!("cannot listen on {bind}:{port}: {e}")))?;
        let port = listener.get_listen_port();
        let options = format!("nolocks,vers=3,tcp,rsize=131072,actimeo=120,port={port},mountport={port}");
        let macos = format!("mount_nfs -o {options} {bind}:/ /path/to/mountpoint");
        let linux = format!("mount.nfs -o user,noacl,{options} {bind}:/ /path/to/mountpoint");
        announce(&Report::new(
            "mount",
            format!(
                "serving {} read-only on {bind}:{port}; files are fetched when first read.\nmount it (this needs the privileges mount always needs):\n  macOS: {macos}\n  Linux: {linux}\nstop serving with Ctrl-C.\n",
                short(&id)
            ),
            json!({"revision": id.to_hex(), "address": bind, "port": port, "mount": {"macos": macos, "linux": linux}}),
        ));
        let stop = async {
            let _ = tokio::signal::ctrl_c().await;
        };
        tokio::select! {
            result = listener.handle_forever() => {
                result.map_err(|e| CliError::new(ErrorKind::Failed, format!("the NFS server stopped: {e}")))
            }
            () = stop => Ok(()),
        }
    })
}
