//! Automations built on the graftwood API and nothing else (task 7.6).
//!
//! Neither needs a checkout, a clone or any state: they ask the server about
//! history and ask it to do the work. They are examples of what the API makes
//! easy, and they are real: `graftwood-bisect` and `graftwood-autorevert` can
//! run in a CI job as they are.

pub mod autorevert;
pub mod bisect;

use std::collections::HashMap;

use graftwood_client::config::{ClientConfig, FileConfig};
use graftwood_client::{Client, ClientError};
use graftwood_core::{ChangesetId, RefName, RepoId};

/// Connect as `gw` would, from the environment (`GW_SERVER`, `GW_REPO`,
/// `GW_TOKEN`, ...).
pub fn connect(env: &HashMap<String, String>) -> Result<(Client, RepoId), String> {
    let config =
        ClientConfig::resolve(None, env, FileConfig::default()).map_err(|e| e.to_string())?;
    let repo = config.require_repo().map_err(|e| e.to_string())?.clone();
    let client = config.connect().map_err(|e| e.to_string())?;
    Ok((client, repo))
}

/// A revision: a ref name or a full changeset ID.
pub fn resolve(client: &mut Client, repo: &RepoId, text: &str) -> Result<ChangesetId, String> {
    if text.len() == 64
        && let Ok(id) = ChangesetId::from_hex(text)
    {
        return match client.get_changeset(repo, &id) {
            Ok(Some(_)) => Ok(id),
            Ok(None) => Err(format!("there is no changeset {text}")),
            Err(e) => Err(e.to_string()),
        };
    }
    let name = RefName::new(text).map_err(|_| {
        format!("{text:?} is not a revision: use a ref name or a full changeset ID")
    })?;
    match client.get_ref(repo, &name) {
        Ok(Some(id)) => Ok(id),
        Ok(None) => Err(format!("there is no ref {text}")),
        Err(e) => Err(e.to_string()),
    }
}

/// Whether a failure is worth trying again.
pub fn transient(err: &ClientError) -> bool {
    err.is_transient()
}
