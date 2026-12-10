//! The agent context a commit may carry: `agent.*` metadata set by `--meta` and the
//! `GRAFTWOOD_AGENT_*` environment variables (`docs/specs/graftwood-agent-context.md`).
//!
//! Recording is opt-in: with no flag and no variable, the map is empty. Only the `agent.` key
//! family is accepted, so a script cannot write a key the server or the git import owns, and a value
//! is a short identifier, never a line of prose.

use std::collections::BTreeMap;

use crate::{Error, Result};

/// The key family a client may record context under.
pub(crate) const FAMILY: &str = "agent.";

/// The longest value, in bytes.
pub(crate) const MAX_VALUE: usize = 256;

/// The environment variables, and the key each one sets.
const ENVIRONMENT: [(&str, &str); 4] = [
    ("GRAFTWOOD_AGENT_NAME", "agent.name"),
    ("GRAFTWOOD_AGENT_MODEL", "agent.model"),
    ("GRAFTWOOD_AGENT_SESSION", "agent.session"),
    ("GRAFTWOOD_AGENT_TASK", "agent.task"),
];

/// The metadata a commit records: the environment's keys, then each `KEY=VALUE` of `flags`, which
/// wins over the environment for a key both set.
///
/// # Errors
///
/// Returns [`Error::BadMetadata`] for a flag with no `=`, a key outside `agent.`, an empty key, or a
/// value that is too long or holds a newline, and for an environment value that is. Nothing is
/// recorded when any is refused.
pub(crate) fn agent_metadata(
    flags: &[String],
    environment: impl Fn(&str) -> Option<String>,
) -> Result<BTreeMap<String, String>> {
    let mut metadata = BTreeMap::new();
    for (variable, key) in ENVIRONMENT {
        if let Some(value) = environment(variable).filter(|value| !value.is_empty()) {
            check_value(variable, &value)?;
            metadata.insert(key.to_owned(), value);
        }
    }
    for flag in flags {
        let bad = |reason: &str| Error::BadMetadata {
            arg: flag.clone(),
            reason: reason.to_owned(),
        };
        let (key, value) = flag
            .split_once('=')
            .ok_or_else(|| bad("it is not KEY=VALUE"))?;
        if !key.starts_with(FAMILY) || key.len() == FAMILY.len() {
            return Err(bad("the key must start with `agent.` and name something"));
        }
        if key.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err(bad("the key holds whitespace or a control character"));
        }
        check_value(flag, value)?;
        metadata.insert(key.to_owned(), value.to_owned());
    }
    Ok(metadata)
}

/// Refuses a value that is not a short, one-line identifier.
fn check_value(arg: &str, value: &str) -> Result<()> {
    let bad = |reason: String| Error::BadMetadata {
        arg: arg.to_owned(),
        reason,
    };
    if value.len() > MAX_VALUE {
        return Err(bad(format!(
            "the value is {} bytes; at most {MAX_VALUE}, and it is an identifier, not prose",
            value.len()
        )));
    }
    if value.contains(['\n', '\r']) {
        return Err(bad("the value holds a newline".to_owned()));
    }
    Ok(())
}

#[cfg(test)]
mod test;
