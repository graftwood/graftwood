//! Undoing a change that broke the main line, on the server.
//!
//! The server builds the revert, checks it applies cleanly to where `main` is
//! now, and lands it, so the job needs no checkout and cannot leave a half
//! done revert behind: either `main` has the revert or it has not moved.

use graftwood_client::Client;
use graftwood_core::{ChangesetId, RefName, RepoId};
use graftwood_proto::{LandOutcome, RevertOutcome, RevertRequest};

/// What a revert attempt did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The revert was made and, unless this was a dry run, landed.
    Reverted {
        revert: ChangesetId,
        landed: Option<ChangesetId>,
    },
    /// The state of `main` already looks as it did before the change.
    NothingToRevert,
    /// Later changes touch what this one changed. Nothing was done. The paths
    /// are listed.
    Conflicts(Vec<String>),
    /// The change is not part of the branch's history, so reverting it there
    /// would undo something that is not there.
    NotOnBranch,
    /// The revert was made but landing it conflicted with what landed since.
    LandConflicts(Vec<String>),
    /// Landing kept losing races. Nothing moved; try again.
    Contended,
}

#[derive(Clone, Debug)]
pub struct Options {
    pub branch: RefName,
    pub author: String,
    pub message: Option<String>,
    /// Make the revert changeset but do not move the branch.
    pub dry_run: bool,
    pub timestamp_secs: i64,
}

pub fn autorevert(
    client: &mut Client,
    repo: &RepoId,
    target: &ChangesetId,
    options: &Options,
) -> Result<Outcome, graftwood_client::ClientError> {
    let Some(head) = client.get_ref(repo, &options.branch)? else {
        return Ok(Outcome::NotOnBranch);
    };
    if !client.is_ancestor(repo, target, &head)? {
        return Ok(Outcome::NotOnBranch);
    }
    let message = match &options.message {
        Some(m) => m.clone(),
        None => {
            let original = client
                .get_changeset(repo, target)?
                .map(|c| c.message().lines().next().unwrap_or("").to_owned())
                .unwrap_or_default();
            format!("Revert \"{original}\"\n\nThis reverts {}.", target.to_hex())
        }
    };
    let outcome = client.revert(
        repo,
        RevertRequest {
            target: *target,
            onto: head,
            author: options.author.clone(),
            message,
            timestamp_secs: options.timestamp_secs,
        },
    )?;
    let created = match outcome {
        RevertOutcome::NothingToRevert => return Ok(Outcome::NothingToRevert),
        RevertOutcome::Conflicts(conflicts) => {
            return Ok(Outcome::Conflicts(
                conflicts.iter().map(|c| c.path.to_string()).collect(),
            ));
        }
        RevertOutcome::Reverted(created) => created,
    };
    if options.dry_run {
        return Ok(Outcome::Reverted {
            revert: created.id,
            landed: None,
        });
    }
    Ok(match client.land(repo, &created.id, &options.branch)? {
        LandOutcome::Landed { tip, .. } => Outcome::Reverted {
            revert: created.id,
            landed: Some(tip),
        },
        LandOutcome::AlreadyLanded { head } => Outcome::Reverted {
            revert: created.id,
            landed: Some(head),
        },
        LandOutcome::Conflicts { conflicts, .. } => {
            Outcome::LandConflicts(conflicts.iter().map(|c| c.path.to_string()).collect())
        }
        LandOutcome::Contended { .. } => Outcome::Contended,
    })
}
