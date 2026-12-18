//! Enforcing permissions on every request (task 7.2, ADR 0048).
//!
//! [`Guarded`] wraps the server as a request handler. For each request it
//! looks at who is asking (the identity the connection authenticated as) and
//! what is being asked, and either refuses with `Forbidden`, passes it on, or
//! passes it on and removes what the caller may not see from the answer. The
//! server itself knows nothing of identities, so every path to it that is not
//! this one (the library, the maintenance commands) stays unrestricted.

use std::sync::Arc;

use graftwood_access::{Perm, Policy, PolicyFile};
use graftwood_core::{Change, Changeset, ChangesetId, RepoId, RepoPath};
use graftwood_net::{Handler, Identity};
use graftwood_proto::ObjectService as _;
use graftwood_proto::wire::{ErrorCode, Reply, Request, Response, WireError};
use graftwood_store::{BlobStore, MetaStore, ObjectKind};

use crate::dispatch::wire_error;
use crate::{Server, ServerError};

/// The placement path recorded for a blob its uploader has not yet put
/// anywhere. It is how a writer proves they know a blob they name.
fn uploaded_by(who: &Identity) -> String {
    format!("\u{1}uploaded/{who}")
}

/// The most changesets a stack is followed through to find what it changes.
const MAX_STACK: usize = 10_000;

/// A server behind the permission policy.
pub struct Guarded<B, M> {
    server: Arc<Server<B, M>>,
    policy: Arc<PolicyFile>,
}

impl<B: BlobStore, M: MetaStore> Guarded<B, M> {
    pub fn new(server: Arc<Server<B, M>>, policy: Arc<PolicyFile>) -> Self {
        Self { server, policy }
    }
}

impl<B: BlobStore + 'static, M: MetaStore + 'static> Handler for Guarded<B, M> {
    /// A request with no identity is an anonymous one.
    fn handle(&self, request: Request) -> Reply {
        self.handle_as(&Identity::anonymous(), request)
    }

    fn handle_as(&self, who: &Identity, request: Request) -> Reply {
        let check = Check {
            server: &self.server,
            who,
            policy: self.policy.current(),
        };
        check.run(request)
    }
}

type Outcome<T> = Result<T, WireError>;

fn forbidden(what: String) -> WireError {
    WireError::new(ErrorCode::Forbidden, what)
}

/// One request being checked.
struct Check<'a, B, M> {
    server: &'a Server<B, M>,
    who: &'a Identity,
    policy: Arc<Policy>,
}

fn repo_of(request: &Request) -> Option<&RepoId> {
    use Request::*;
    match request {
        Ping => None,
        GetChangeset { repo, .. }
        | GetRootTree { repo, .. }
        | GetTree { repo, .. }
        | GetBlob { repo, .. }
        | UploadBlob { repo, .. }
        | UploadBlobs { repo, .. }
        | MissingBlobs { repo, .. }
        | CreateChangeset { repo, .. }
        | GetRef { repo, .. }
        | ListRefs { repo }
        | MoveRef { repo, .. }
        | DeleteRef { repo, .. }
        | RefUpdates { repo, .. }
        | Land { repo, .. }
        | Merge { repo, .. }
        | Rebase { repo, .. }
        | RebaseStack { repo, .. }
        | Revert { repo, .. }
        | History { repo, .. }
        | DiffChangesets { repo, .. }
        | DiffAgainstMergeBase { repo, .. }
        | MergeBases { repo, .. }
        | IsAncestor { repo, .. }
        | IsLanded { repo, .. }
        | ListUnlanded { repo, .. }
        | PathHistory { repo, .. }
        | Blame { repo, .. }
        | CopiesIn { repo, .. }
        | SearchPaths { repo, .. }
        | ChangesetsForGit { repo, .. }
        | GitForChangesets { repo, .. }
        | RecordGitCommits { repo, .. }
        | CanReadAll { repo } => Some(repo),
    }
}

impl<B: BlobStore, M: MetaStore> Check<'_, B, M> {
    fn can(&self, repo: &RepoId, path: &str, perm: Perm) -> bool {
        self.policy.allows(self.who, repo, path, perm)
    }

    fn require(&self, repo: &RepoId, path: &str, perm: Perm) -> Outcome<()> {
        if self.can(repo, path, perm) {
            Ok(())
        } else {
            let at = if path.is_empty() {
                "this repository".to_owned()
            } else {
                path.to_owned()
            };
            Err(forbidden(format!(
                "{} may not {} {at} in {repo}",
                self.who,
                perm.name()
            )))
        }
    }

    fn full_read(&self, repo: &RepoId) -> bool {
        self.policy.allows_everywhere(self.who, repo, Perm::Read)
    }

    fn pass(&self, request: Request) -> Reply {
        self.server.dispatch(request)
    }

    fn lookup(&self, repo: &RepoId, id: &ChangesetId) -> Outcome<Changeset> {
        match self.server.get_changeset(repo, id) {
            Ok(Some(c)) => Ok(c),
            Ok(None) => Err(wire_error(&ServerError::MissingChangeset(*id))),
            Err(e) => Err(wire_error(&e)),
        }
    }

    /// May the caller see every path this changeset touches?
    fn all_readable(&self, repo: &RepoId, cs: &Changeset) -> bool {
        cs.changes()
            .iter()
            .all(|c| self.can(repo, c.path().as_str(), Perm::Read))
    }

    fn require_write_on(&self, repo: &RepoId, changes: &[Change]) -> Outcome<()> {
        for change in changes {
            self.require(repo, change.path().as_str(), Perm::Write)?;
        }
        Ok(())
    }

    /// The changes of `tip` and of its first-parent ancestors that `onto` does
    /// not have: what rebasing or landing the stack would apply.
    fn stack_changes(
        &self,
        repo: &RepoId,
        tip: &ChangesetId,
        onto: &ChangesetId,
    ) -> Outcome<Vec<Change>> {
        let mut out = Vec::new();
        let mut at = *tip;
        for _ in 0..MAX_STACK {
            if self
                .server
                .is_ancestor(repo, &at, onto)
                .map_err(|e| wire_error(&e))?
            {
                return Ok(out);
            }
            let cs = self.lookup(repo, &at)?;
            out.extend(cs.changes().iter().cloned());
            match cs.first_parent() {
                Some(parent) => at = *parent,
                None => return Ok(out),
            }
        }
        Err(WireError::new(
            ErrorCode::LimitExceeded,
            "this stack is too long to check permissions for",
        ))
    }

    /// Does the caller know this blob well enough to name it in a change?
    /// They do if they could read it where it is, or sent it themselves.
    fn knows_blob(&self, repo: &RepoId, blob: &[u8; 32]) -> Outcome<bool> {
        let places = self
            .server
            .meta()
            .placements(repo, ObjectKind::Blob, blob)
            .map_err(|e| wire_error(&e.into()))?;
        let mine = uploaded_by(self.who);
        Ok(places
            .iter()
            .any(|p| *p == mine || (!p.starts_with('\u{1}') && self.can(repo, p, Perm::Read))))
    }

    fn run(&self, request: Request) -> Reply {
        let Some(repo) = repo_of(&request).cloned() else {
            return self.pass(request); // ping
        };
        let repo = &repo;
        // Someone with no permission at all learns nothing, not even that the
        // repository exists.
        if ![Perm::Read, Perm::Write, Perm::Admin]
            .into_iter()
            .any(|p| self.policy.allows_somewhere(self.who, repo, p))
        {
            return Err(forbidden(format!("{} has no access to {repo}", self.who)));
        }
        let full = self.full_read(repo);

        match request {
            Request::Ping => self.pass(request),

            // ---- objects, by ID ----
            Request::GetChangeset { ref id, .. } => {
                if !full {
                    match self.server.get_changeset(repo, id) {
                        Ok(Some(cs)) if !self.all_readable(repo, &cs) => {
                            return Err(forbidden(format!(
                                "{} may not read this changeset: it changes paths outside what they may read",
                                self.who
                            )));
                        }
                        Ok(_) => {}
                        Err(e) => return Err(wire_error(&e)),
                    }
                }
                self.pass(request)
            }
            Request::GetRootTree { .. } => {
                if !self.policy.may_list(self.who, repo, "") {
                    return Err(forbidden(format!("{} may not list {repo}", self.who)));
                }
                self.pass(request)
            }
            Request::GetTree { ref id, .. } => {
                if !full {
                    let places = self
                        .server
                        .meta()
                        .placements(repo, ObjectKind::Tree, id.as_bytes())
                        .map_err(|e| wire_error(&e.into()))?;
                    if !places
                        .iter()
                        .any(|d| !d.starts_with('\u{1}') && self.policy.may_list(self.who, repo, d))
                    {
                        return Err(forbidden(format!(
                            "{} may not read this directory of {repo}",
                            self.who
                        )));
                    }
                }
                self.pass(request)
            }
            Request::GetBlob { ref id, .. } => {
                if !full {
                    let places = self
                        .server
                        .meta()
                        .placements(repo, ObjectKind::Blob, id.as_bytes())
                        .map_err(|e| wire_error(&e.into()))?;
                    if !places
                        .iter()
                        .any(|p| !p.starts_with('\u{1}') && self.can(repo, p, Perm::Read))
                    {
                        return Err(forbidden(format!(
                            "{} may not read this file of {repo}",
                            self.who
                        )));
                    }
                }
                self.pass(request)
            }

            // ---- writing ----
            Request::UploadBlob { ref id, .. } => {
                if !self.policy.allows_somewhere(self.who, repo, Perm::Write) {
                    return Err(forbidden(format!("{} may not write to {repo}", self.who)));
                }
                let id = *id.as_bytes();
                let reply = self.pass(request);
                if reply.is_ok() && !full {
                    self.server
                        .meta()
                        .add_placements(
                            repo,
                            &[graftwood_store::Placement {
                                kind: ObjectKind::Blob,
                                id,
                                path: uploaded_by(self.who),
                            }],
                        )
                        .map_err(|e| wire_error(&e.into()))?;
                }
                reply
            }
            Request::UploadBlobs { ref blobs, .. } => {
                if !self.policy.allows_somewhere(self.who, repo, Perm::Write) {
                    return Err(forbidden(format!("{} may not write to {repo}", self.who)));
                }
                let places: Vec<graftwood_store::Placement> = blobs
                    .iter()
                    .map(|(id, _)| graftwood_store::Placement {
                        kind: ObjectKind::Blob,
                        id: *id.as_bytes(),
                        path: uploaded_by(self.who),
                    })
                    .collect();
                let reply = self.pass(request);
                if reply.is_ok() && !full {
                    self.server
                        .meta()
                        .add_placements(repo, &places)
                        .map_err(|e| wire_error(&e.into()))?;
                }
                reply
            }
            Request::MissingBlobs { .. } => {
                if !self.policy.allows_somewhere(self.who, repo, Perm::Write) {
                    return Err(forbidden(format!("{} may not write to {repo}", self.who)));
                }
                self.pass(request)
            }
            Request::CreateChangeset { ref new, .. } => {
                self.require_write_on(repo, &new.changes)?;
                if !full {
                    for change in &new.changes {
                        if let Change::Upsert { blob, path, .. } = change
                            && !self.knows_blob(repo, blob.as_bytes())?
                        {
                            return Err(forbidden(format!(
                                "{} may not put {blob} at {path}: it is not a file they can read or one they uploaded",
                                self.who
                            )));
                        }
                    }
                }
                self.pass(request)
            }

            Request::CanReadAll { .. } => Ok(Response::Bool(self.policy.allows_everywhere(
                self.who,
                repo,
                Perm::Read,
            ))),

            // ---- git import mappings (ADR 0068) ----
            Request::ChangesetsForGit { .. } | Request::GitForChangesets { .. } => {
                if !self.policy.allows_somewhere(self.who, repo, Perm::Read) {
                    return Err(forbidden(format!(
                        "{} may not read the git mapping of {repo}",
                        self.who
                    )));
                }
                self.pass(request)
            }
            Request::RecordGitCommits { .. } => {
                if !(full && self.policy.allows_everywhere(self.who, repo, Perm::Write)) {
                    return Err(forbidden(format!(
                        "{} may not record git mappings for {repo}: it needs read and write access to all of it",
                        self.who
                    )));
                }
                self.pass(request)
            }

            // ---- refs ----
            Request::GetRef { .. } | Request::ListRefs { .. } | Request::RefUpdates { .. } => {
                self.pass(request)
            }
            Request::MoveRef { .. } | Request::DeleteRef { .. } => {
                self.require(repo, "", Perm::Admin)?;
                self.pass(request)
            }

            // ---- integrating work ----
            Request::Land {
                ref tip,
                ref target,
                ..
            } => {
                let head = self
                    .server
                    .get_ref(repo, target)
                    .map_err(|e| wire_error(&e))?;
                match head {
                    Some(head) => {
                        let changes = self.stack_changes(repo, tip, &head)?;
                        self.require_write_on(repo, &changes)?;
                    }
                    // Landing on a ref that does not exist creates the ref.
                    None => self.require(repo, "", Perm::Admin)?,
                }
                self.pass(request)
            }
            Request::Rebase { ref id, .. } => {
                let cs = self.lookup(repo, id)?;
                self.require_write_on(repo, cs.changes())?;
                self.pass(request)
            }
            Request::RebaseStack {
                ref tip, ref onto, ..
            } => {
                let changes = self.stack_changes(repo, tip, onto)?;
                self.require_write_on(repo, &changes)?;
                self.pass(request)
            }
            Request::Revert { request: ref r, .. } => {
                let target = self.lookup(repo, &r.target)?;
                self.require_write_on(repo, target.changes())?;
                self.pass(request)
            }
            Request::Merge { .. } => {
                // A merge can touch anything either side changed.
                if !(full && self.policy.allows_everywhere(self.who, repo, Perm::Write)) {
                    return Err(forbidden(format!(
                        "{} may not merge in {repo}: merging needs read and write access to all of it",
                        self.who
                    )));
                }
                self.pass(request)
            }

            // ---- queries ----
            Request::MergeBases { .. } | Request::IsAncestor { .. } | Request::IsLanded { .. } => {
                self.pass(request)
            }
            Request::Blame { ref path, .. } | Request::PathHistory { ref path, .. } => {
                let path = path.as_str().to_owned();
                self.require(repo, &path, Perm::Read)?;
                let reply = self.pass(request);
                if full {
                    reply
                } else {
                    self.filter(repo, reply)
                }
            }
            Request::History { .. }
            | Request::DiffChangesets { .. }
            | Request::DiffAgainstMergeBase { .. }
            | Request::ListUnlanded { .. }
            | Request::CopiesIn { .. }
            | Request::SearchPaths { .. } => {
                let reply = self.pass(request);
                if full {
                    reply
                } else {
                    self.filter(repo, reply)
                }
            }
        }
    }

    /// Remove from an answer whatever the caller may not see.
    fn filter(&self, repo: &RepoId, reply: Reply) -> Reply {
        let readable = |p: &RepoPath| self.can(repo, p.as_str(), Perm::Read);
        Ok(match reply? {
            Response::Diff(mut entries) => {
                entries.retain(|e| readable(e.path()));
                Response::Diff(entries)
            }
            Response::MergeBaseDiff(mut diff) => {
                diff.entries.retain(|e| readable(e.path()));
                Response::MergeBaseDiff(diff)
            }
            Response::Copies(mut records) => {
                records.retain(|r| readable(&r.destination) && readable(&r.source));
                Response::Copies(records)
            }
            Response::Search(mut page) => {
                page.files.retain(|(p, _)| readable(p));
                Response::Search(page)
            }
            Response::History(mut page) => {
                page.entries
                    .retain(|e| self.all_readable(repo, &e.changeset));
                Response::History(page)
            }
            Response::PathHistory(mut page) => {
                page.entries
                    .retain(|e| self.all_readable(repo, &e.changeset));
                Response::PathHistory(page)
            }
            Response::Unlanded(mut page) => {
                let mut kept = Vec::new();
                for entry in page.entries {
                    let cs = self.lookup(repo, &entry.id)?;
                    if self.all_readable(repo, &cs) {
                        kept.push(entry);
                    }
                }
                page.entries = kept;
                Response::Unlanded(page)
            }
            other => other,
        })
    }
}
