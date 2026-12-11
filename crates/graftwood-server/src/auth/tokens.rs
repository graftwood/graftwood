//! The tokens file and the in-memory index the server checks requests against.
//!
//! The file is JSON, `{"version":1,"tokens":[...]}`, mode `0600`, replaced atomically on every change.
//! It holds each token's hash and never the token. The server rereads it when its modification time
//! changes, looked at most once a second, so a token created or revoked takes effect without a restart.

use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::types::{Entry, Kind, Principal, Scope};
use crate::{Error, Result};

/// How often the file is looked at for a change.
const RELOAD_EVERY: Duration = Duration::from_secs(1);

/// The longest a token may live.
pub(crate) const MAX_LIFETIME: Duration = Duration::from_secs(365 * 24 * 60 * 60);

#[derive(Serialize, Deserialize)]
struct File {
    version: u32,
    tokens: Vec<Entry>,
}

fn fail(path: &Path, message: impl std::fmt::Display) -> Error {
    Error::Tokens {
        path: path.to_owned(),
        message: message.to_string(),
    }
}

/// Milliseconds since the epoch.
pub(crate) fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
        })
}

/// The hex BLAKE3 hash of a token.
pub(crate) fn hash_of(token: &str) -> String {
    blake3::hash(token.as_bytes()).to_hex().to_string()
}

/// The base64url alphabet.
const ALPHABET: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// A fresh token: `gw1_` and 256 random bits as 43 base64url characters.
fn new_token() -> std::io::Result<String> {
    let mut bytes = [0_u8; 32];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut bytes)?;
    let mut text = String::from("gw1_");
    for chunk in bytes.chunks(3) {
        let mut group = 0_u32;
        for (at, byte) in chunk.iter().enumerate() {
            group |= u32::from(*byte) << (16 - 8 * at);
        }
        let digits = chunk.len() + 1;
        for at in 0..digits {
            let index = usize::try_from((group >> (18 - 6 * at)) & 0x3F).unwrap_or(0);
            text.push(char::from(ALPHABET[index]));
        }
    }
    Ok(text)
}

/// Reads and checks the tokens file at `path`.
///
/// # Errors
///
/// Returns [`Error::Tokens`] when it cannot be read, other users can read or write it, it does not
/// parse, or an entry is malformed.
pub(crate) fn load(path: &Path) -> Result<Vec<Entry>> {
    check_mode(path)?;
    let text = std::fs::read_to_string(path).map_err(|error| fail(path, error))?;
    let file: File = serde_json::from_str(&text).map_err(|error| fail(path, error))?;
    if file.version != 1 {
        return Err(fail(path, format!("unknown version {}", file.version)));
    }
    let mut seen = std::collections::HashSet::new();
    for entry in &file.tokens {
        let valid_id = entry.hash.len() == 64
            && entry.hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            && entry.id == entry.hash[..12];
        if !valid_id || !seen.insert(entry.hash.clone()) {
            return Err(fail(
                path,
                format!("token {} is malformed or repeated", entry.id),
            ));
        }
        if entry.scopes.is_empty() {
            return Err(fail(path, format!("token {} has no scopes", entry.id)));
        }
    }
    Ok(file.tokens)
}

#[cfg(unix)]
fn check_mode(path: &Path) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = std::fs::metadata(path)
        .map_err(|error| fail(path, error))?
        .permissions()
        .mode();
    if mode & 0o077 != 0 {
        return Err(fail(
            path,
            format!(
                "mode {:o} lets other users read or write it; run chmod 600",
                mode & 0o777
            ),
        ));
    }
    Ok(())
}

#[cfg(not(unix))]
fn check_mode(_path: &Path) -> Result<()> {
    Ok(())
}

/// Replaces the file with `entries`, atomically, mode `0600`.
fn save(path: &Path, entries: &[Entry]) -> Result<()> {
    let text = serde_json::to_string_pretty(&serde_json::json!({
        "version": 1,
        "tokens": entries,
    }))
    .map_err(|error| fail(path, error))?;
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(".tmp");
    let temporary = PathBuf::from(temporary);
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options
        .open(&temporary)
        .map_err(|error| fail(path, error))?;
    file.write_all(text.as_bytes())
        .and_then(|()| file.write_all(b"\n"))
        .and_then(|()| file.sync_all())
        .map_err(|error| fail(path, error))?;
    std::fs::rename(&temporary, path).map_err(|error| fail(path, error))
}

/// What a new token is for.
pub(crate) struct NewToken {
    pub(crate) principal: String,
    pub(crate) kind: Kind,
    pub(crate) scopes: Vec<Scope>,
    pub(crate) paths: Vec<String>,
    pub(crate) lifetime: Duration,
}

/// Adds a token to the file, creating the file if it is missing, and returns the token, which is
/// shown once and kept nowhere.
///
/// # Errors
///
/// Returns [`Error::Tokens`] when the arguments are not valid or the file cannot be read or written.
pub(crate) fn create(path: &Path, spec: &NewToken, now: u64) -> Result<String> {
    let valid_name = !spec.principal.is_empty()
        && spec.principal.len() <= 64
        && spec.principal.bytes().all(|byte| {
            byte.is_ascii_lowercase() || byte.is_ascii_digit() || b"._-".contains(&byte)
        });
    if !valid_name {
        return Err(fail(
            path,
            format!(
                "{:?} is not a principal id: 1 to 64 of a-z 0-9 . _ -",
                spec.principal
            ),
        ));
    }
    if spec.scopes.is_empty() {
        return Err(fail(path, "a token needs at least one scope"));
    }
    if spec.lifetime.is_zero() || spec.lifetime > MAX_LIFETIME {
        return Err(fail(path, "a token lives from one second to 365 days"));
    }
    for prefix in &spec.paths {
        graftwood_core::RepoPath::new(prefix.as_str())
            .map_err(|error| fail(path, format!("{prefix:?} is not a path: {error}")))?;
    }
    let mut entries = if path.exists() {
        load(path)?
    } else {
        Vec::new()
    };
    let token = new_token().map_err(|error| fail(path, format!("no random source: {error}")))?;
    let hash = hash_of(&token);
    entries.push(Entry {
        id: hash[..12].to_owned(),
        hash,
        principal: Principal {
            id: spec.principal.clone(),
            kind: spec.kind,
        },
        scopes: spec.scopes.clone(),
        paths: spec.paths.clone(),
        expires: now.saturating_add(u64::try_from(spec.lifetime.as_millis()).unwrap_or(u64::MAX)),
        created: now,
    });
    save(path, &entries)?;
    Ok(token)
}

/// Which tokens to revoke.
pub(crate) enum Selector {
    /// One token, by its id.
    Id(String),
    /// Every token of a principal.
    Principal(String),
}

/// Removes the matching tokens and returns how many there were.
///
/// # Errors
///
/// Returns [`Error::Tokens`] when the file cannot be read or written, or nothing matches.
pub(crate) fn revoke(path: &Path, selector: &Selector) -> Result<usize> {
    let mut entries = load(path)?;
    let before = entries.len();
    entries.retain(|entry| match selector {
        Selector::Id(id) => &entry.id != id,
        Selector::Principal(name) => &entry.principal.id != name,
    });
    let removed = before - entries.len();
    if removed == 0 {
        return Err(fail(path, "no token matches"));
    }
    save(path, &entries)?;
    Ok(removed)
}

/// The tokens a server checks against, reloaded when the file changes.
#[derive(Debug)]
pub(crate) struct Tokens {
    path: PathBuf,
    state: Mutex<State>,
}

/// What identifies one version of the file: its modification time, which alone can repeat on a
/// filesystem with coarse timestamps, with its length and, on Unix, its inode (the file is replaced
/// by a rename, so every change is a new inode).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
    inode: u64,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let meta = std::fs::metadata(path).ok()?;
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(&meta);
    #[cfg(not(unix))]
    let inode = 0;
    Some(Stamp {
        modified: meta.modified().ok(),
        len: meta.len(),
        inode,
    })
}

#[derive(Debug)]
struct State {
    by_hash: HashMap<String, Arc<Entry>>,
    seen: Option<Stamp>,
    checked: Instant,
    /// The last reload error that was reported, so a bad file is reported once.
    reported: Option<String>,
}

impl Tokens {
    /// Reads the file once; a server does not start on a file it cannot use.
    pub(crate) fn open(path: &Path) -> Result<Self> {
        // Stamped before it is read, so a change made in between is noticed by the next reload.
        let seen = stamp(path);
        let entries = load(path)?;
        Ok(Self {
            path: path.to_owned(),
            state: Mutex::new(State {
                by_hash: index(entries),
                seen,
                checked: Instant::now(),
                reported: None,
            }),
        })
    }

    /// The entry for `token`, if it is known and has not expired.
    pub(crate) fn find(&self, token: &str) -> Option<Arc<Entry>> {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        if state.checked.elapsed() >= RELOAD_EVERY {
            state.checked = Instant::now();
            self.reload(&mut state);
        }
        let entry = state.by_hash.get(&hash_of(token))?;
        (entry.expires > now_ms()).then(|| Arc::clone(entry))
    }

    fn reload(&self, state: &mut State) {
        let modified = stamp(&self.path);
        if modified == state.seen {
            return;
        }
        match load(&self.path) {
            Ok(entries) => {
                state.by_hash = index(entries);
                state.seen = modified;
                state.reported = None;
            }
            Err(error) => {
                // Keep the last good set: a bad edit must neither open nor lock the server.
                let message = error.to_string();
                if state.reported.as_deref() != Some(message.as_str()) {
                    eprintln!("graftwood-server: keeping the last good tokens: {message}");
                    state.reported = Some(message);
                }
            }
        }
    }
}

fn index(entries: Vec<Entry>) -> HashMap<String, Arc<Entry>> {
    entries
        .into_iter()
        .map(|entry| (entry.hash.clone(), Arc::new(entry)))
        .collect()
}
