//! The tokens `gw` sends to servers that require them
//! (`docs/specs/graftwood-access-control.md`).
//!
//! A token comes from `GRAFTWOOD_TOKEN`, or from the credentials file, a JSON map from a remote to a
//! token kept in `$XDG_CONFIG_HOME/graftwood/credentials` (`~/.config/graftwood/credentials`), mode
//! `0600`. A remote is a server's URL, with its path: `https://host` is the whole host, and
//! `https://host/acme/demo` one repository on it. A token is sent only to the remotes under the one it
//! was stored for, longest match first and by whole path components, so a token for `host/acme/demo` goes
//! to that repository and one for `host` to every repository on it, and a working copy whose `.gw/config`
//! names another host cannot make `gw` hand a token over: the environment's token is sent only to a server
//! named with `--server` or `GRAFTWOOD_SERVER`, and the file's only to the remotes under its key.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

/// The environment variable that holds a token.
pub(crate) const TOKEN_ENV: &str = "GRAFTWOOD_TOKEN";

#[derive(Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    tokens: BTreeMap<String, String>,
}

fn fail(path: &Path, message: impl std::fmt::Display) -> Error {
    Error::Credentials {
        path: path.to_owned(),
        message: message.to_string(),
    }
}

/// The conversion of an I/O error on `path` into a credentials error.
fn io_error(path: &Path) -> impl Fn(std::io::Error) -> Error + '_ {
    move |error| fail(path, error)
}

/// `scheme://host:port/path`, scheme and host in lower case, or the `unix:` path: the key a token is
/// stored under, and what a remote is matched against.
#[must_use]
pub(crate) fn remote_key(url: &str) -> Option<String> {
    crate::link::normalize(url)
}

/// Whether the token stored under `key` covers `remote`: the same remote, or one below it by whole path
/// components. A socket is matched exactly.
fn covers(key: &str, remote: &str) -> bool {
    key == remote
        || (!key.starts_with("unix:")
            && remote
                .strip_prefix(key)
                .is_some_and(|rest| rest.starts_with('/')))
}

/// The credentials file, if the user has a home to keep it in.
#[must_use]
pub(crate) fn file_path() -> Option<PathBuf> {
    Some(crate::remote::user_config()?.with_file_name("credentials"))
}

fn read(path: &Path) -> Result<File> {
    if !path.exists() {
        return Ok(File::default());
    }
    check_mode(path)?;
    let text = std::fs::read_to_string(path).map_err(io_error(path))?;
    serde_json::from_str(&text).map_err(|error| fail(path, error))
}

#[cfg(unix)]
fn check_mode(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path)
        .map_err(io_error(path))?
        .permissions()
        .mode();
    if mode & 0o077 != 0 {
        return Err(fail(
            path,
            format!(
                "mode {:o} lets other users read it; run chmod 600 {}",
                mode & 0o777,
                path.display()
            ),
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_mode(_path: &Path) -> Result<()> {
    Ok(())
}

fn write(path: &Path, file: &File) -> Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    std::fs::create_dir_all(parent).map_err(io_error(path))?;
    let text = serde_json::to_string_pretty(file).map_err(|error| fail(path, error))?;
    let staging = path.with_extension(format!("tmp-{}", std::process::id()));
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut handle = options.open(&staging).map_err(io_error(path))?;
    handle
        .write_all(text.as_bytes())
        .and_then(|()| handle.write_all(b"\n"))
        .and_then(|()| handle.sync_all())
        .map_err(io_error(path))?;
    std::fs::rename(&staging, path).map_err(io_error(path))
}

/// The token stored in `path` for `origin`.
///
/// # Errors
///
/// Returns [`Error::Credentials`] when the file is readable by other users or does not parse.
pub(crate) fn lookup_in(path: &Path, remote: &str) -> Result<Option<String>> {
    let file = read(path)?;
    Ok(best_key(&file, remote).and_then(|key| file.tokens.get(&key).cloned()))
}

/// The key of the token that covers `remote` in `path`, the longest one when several do.
///
/// # Errors
///
/// Returns [`Error::Credentials`] when the file is readable by other users or does not parse.
pub(crate) fn matching_key_in(path: &Path, remote: &str) -> Result<Option<String>> {
    Ok(best_key(&read(path)?, remote))
}

fn best_key(file: &File, remote: &str) -> Option<String> {
    file.tokens
        .keys()
        .filter(|key| covers(key, remote))
        .max_by_key(|key| key.len())
        .cloned()
}

/// Stores `token` for `origin` in `path`, keeping the other entries.
///
/// # Errors
///
/// Returns [`Error::Credentials`] when the file cannot be read or written.
pub(crate) fn store_in(path: &Path, origin: &str, token: &str) -> Result<()> {
    let mut file = read(path)?;
    file.tokens.insert(origin.to_owned(), token.to_owned());
    write(path, &file)
}

/// Removes the token stored for `origin`; whether there was one.
///
/// # Errors
///
/// Returns [`Error::Credentials`] when the file cannot be read or written.
pub(crate) fn remove_in(path: &Path, origin: &str) -> Result<bool> {
    let mut file = read(path)?;
    let had = file.tokens.remove(origin).is_some();
    if had {
        write(path, &file)?;
    }
    Ok(had)
}

/// The token to send to `server`: `GRAFTWOOD_TOKEN` when the server was named with `--server` or
/// `GRAFTWOOD_SERVER` (`named`), else the one stored for its origin.
///
/// # Errors
///
/// Returns [`Error::Credentials`] when the credentials file is unusable.
pub(crate) fn token_for(server: &str, named: bool) -> Result<Option<String>> {
    if named
        && let Some(token) = std::env::var(TOKEN_ENV)
            .ok()
            .filter(|token| !token.is_empty())
    {
        return Ok(Some(token));
    }
    match (file_path(), remote_key(server)) {
        (Some(path), Some(remote)) => lookup_in(&path, &remote),
        _ => Ok(None),
    }
}

#[cfg(test)]
mod test;
