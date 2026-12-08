//! The one remote: the server a working copy, or a person, talks to, set once.
//!
//! A Graftwood repository has one authority, so there is one remote and it has no name:
//! a URL. It is stored as a `remote = URL` line in `.gw/config` (a working copy's own) or
//! in the user's `$XDG_CONFIG_HOME/graftwood/config` (`~/.config/graftwood/config`), and
//! [`resolve`] applies the precedence: `--server`, `GRAFTWOOD_SERVER`, the working copy's
//! remote, the user's, then the local default.
//!
//! A URL that carries a user name or password is refused, so a secret never lands in a
//! config file, and a working copy's config is treated as untrusted input: it can come in
//! an archive and name any host, so nothing here sends anything anywhere.

use std::path::{Path, PathBuf};

use crate::workcopy::{self, STATE_DIR};
use crate::{Error, Result};

const CONFIG_FILE: &str = "config";
const KEY: &str = "remote";

/// Where a remote was found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Source {
    /// `--server` or `GRAFTWOOD_SERVER`.
    Flag,
    /// A working copy's `.gw/config`.
    WorkingCopy,
    /// A working copy's `.gw/state`, from before it had a config.
    State,
    /// The user's config file.
    User,
    /// The local default.
    Default,
}

/// The server to talk to for a command run in `dir` (when it is a working copy):
/// `explicit` (from `--server` or the environment) first, then the working copy's remote,
/// then the user's, then `default`.
#[must_use]
pub(crate) fn resolve(
    explicit: Option<&str>,
    dir: Option<&Path>,
    default: &str,
) -> (String, Source) {
    resolve_with(explicit, dir, default, user_remote())
}

/// [`resolve`] with the user's remote given, so the order can be tested without a home
/// directory.
#[must_use]
pub(crate) fn resolve_with(
    explicit: Option<&str>,
    dir: Option<&Path>,
    default: &str,
    user: Option<String>,
) -> (String, Source) {
    if let Some(url) = explicit {
        return (url.to_owned(), Source::Flag);
    }
    if let Some(dir) = dir.filter(|dir| workcopy::is_working_copy(dir)) {
        if let Some(url) = working_copy_remote(dir) {
            return (url, Source::WorkingCopy);
        }
        if let Ok(state) = workcopy::load(dir) {
            return (state.server, Source::State);
        }
    }
    match user {
        Some(url) => (url, Source::User),
        None => (default.to_owned(), Source::Default),
    }
}

/// The remote a working copy's `.gw/config` names.
#[must_use]
pub(crate) fn working_copy_remote(root: &Path) -> Option<String> {
    read(&working_copy_config(root))
}

/// The remote in the user's config file.
#[must_use]
pub fn user_remote() -> Option<String> {
    read(&user_config()?)
}

/// `.gw/config` of the working copy at `root`.
#[must_use]
pub(crate) fn working_copy_config(root: &Path) -> PathBuf {
    root.join(STATE_DIR).join(CONFIG_FILE)
}

/// The user's config file: `$XDG_CONFIG_HOME/graftwood/config`, or
/// `~/.config/graftwood/config`.
#[must_use]
pub(crate) fn user_config() -> Option<PathBuf> {
    let base = match std::env::var_os("XDG_CONFIG_HOME").filter(|dir| !dir.is_empty()) {
        Some(dir) => PathBuf::from(dir),
        None => {
            PathBuf::from(std::env::var_os("HOME").filter(|dir| !dir.is_empty())?).join(".config")
        }
    };
    Some(base.join("graftwood").join(CONFIG_FILE))
}

/// Writes `url` as the remote in `path`, creating its directory, and keeping any other
/// line the file has. The write is atomic: a sibling is renamed into place.
///
/// # Errors
///
/// Returns [`Error::BadRemote`] for a URL that is not `http://`, `https://`, or `unix:`, or
/// that carries a user name or password, and [`Error::Io`] when the file cannot be written.
pub(crate) fn write(path: &Path, url: &str) -> Result<()> {
    validate(url)?;
    let kept: Vec<String> = std::fs::read_to_string(path)
        .unwrap_or_default()
        .lines()
        .filter(|line| parse(line).is_none_or(|(key, _)| key != KEY))
        .map(str::to_owned)
        .collect();
    let mut text = kept.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    text.push_str(KEY);
    text.push_str(" = ");
    text.push_str(url);
    text.push('\n');
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(workcopy::io_error(parent))?;
    let staging = path.with_extension(format!("tmp-{}", std::process::id()));
    std::fs::write(&staging, text).map_err(workcopy::io_error(&staging))?;
    std::fs::rename(&staging, path).map_err(workcopy::io_error(path))
}

/// Refuses a remote that is not a server address or that carries a secret.
///
/// # Errors
///
/// Returns [`Error::BadRemote`] naming what is wrong.
pub(crate) fn validate(url: &str) -> Result<()> {
    let bad = |reason: &str| Error::BadRemote {
        url: url.to_owned(),
        reason: reason.to_owned(),
    };
    if let Some(path) = url.strip_prefix("unix:") {
        return if path.is_empty() {
            Err(bad("a unix: remote needs a socket path"))
        } else {
            Ok(())
        };
    }
    let Some(rest) = url
        .strip_prefix("http://")
        .or_else(|| url.strip_prefix("https://"))
    else {
        return Err(bad("it is not an http://, https://, or unix: address"));
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if authority.contains('@') {
        return Err(bad(
            "it carries a user name or password, and a secret does not belong in a config file",
        ));
    }
    if authority.is_empty() {
        return Err(bad("it has no host"));
    }
    Ok(())
}

/// Asks `client`'s server whether the working copy's base changeset exists there: the only
/// question a working copy's remote is sent before anything else, so one pointed at a host
/// that does not hold its history (a moved server, or a config from elsewhere) stops here
/// with nothing sent but the question.
///
/// # Errors
///
/// Returns [`Error::WrongRepository`] naming both servers when the base is unknown, and the
/// server's own error for any other failure.
pub(crate) fn confirm_base(
    client: &crate::ServerClient,
    state: &crate::workcopy::State,
    remote: &str,
) -> Result<()> {
    if remote == state.server {
        return Ok(());
    }
    match client.changeset(state.base) {
        Ok(_) => Ok(()),
        Err(Error::Server { code, .. }) if code == "NotFound" => Err(Error::WrongRepository {
            remote: remote.to_owned(),
            recorded: state.server.clone(),
            base: state.base.to_string(),
        }),
        Err(error) => Err(error),
    }
}

/// The remote in the file at `path`, if it has one.
fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path)
        .ok()?
        .lines()
        .find_map(|line| {
            let (key, value) = parse(line)?;
            (key == KEY && !value.is_empty()).then(|| value.to_owned())
        })
}

/// A `key = value` line, or `None` for a blank line or a comment.
fn parse(line: &str) -> Option<(&str, &str)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let (key, value) = line.split_once('=')?;
    Some((key.trim(), value.trim()))
}

#[cfg(test)]
mod test;
