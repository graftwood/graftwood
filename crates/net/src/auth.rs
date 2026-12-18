//! Deciding who may connect.
//!
//! The hello carries opaque credentials. What they mean is up to the
//! [`Authenticator`] the server is built with, and a successful check yields
//! an [`Identity`] that every request on the connection is made as (ADR 0047).
//! [`TokenAuth`] is the real implementation: a file of hashed tokens, one per
//! person, CI job, agent or tier, reloaded when it changes so a token can be
//! revoked without a restart.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// What sort of caller an identity is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Kind {
    Person,
    /// A CI job or other automation run.
    Job,
    Agent,
    /// A tier (cache or daemon) acting for the clients it serves.
    Service,
    /// Whoever holds the one shared secret (`GRAFTWOOD_TOKEN`).
    Shared,
    /// Nobody was asked: an open server or a local socket.
    Anonymous,
}

impl Kind {
    pub fn as_str(self) -> &'static str {
        match self {
            Kind::Person => "person",
            Kind::Job => "job",
            Kind::Agent => "agent",
            Kind::Service => "service",
            Kind::Shared => "shared",
            Kind::Anonymous => "anonymous",
        }
    }

    /// The kinds a token file may name (the last two are not issued).
    fn parse(text: &str) -> Option<Kind> {
        Some(match text {
            "person" => Kind::Person,
            "job" => Kind::Job,
            "agent" => Kind::Agent,
            "service" => Kind::Service,
            _ => return None,
        })
    }
}

/// Who is on the other end of a connection.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Identity {
    pub name: String,
    pub kind: Kind,
}

impl Identity {
    pub fn new(name: impl Into<String>, kind: Kind) -> Self {
        Self {
            name: name.into(),
            kind,
        }
    }

    pub fn anonymous() -> Self {
        Self::new("anonymous", Kind::Anonymous)
    }
}

impl fmt::Display for Identity {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.kind.as_str(), self.name)
    }
}

/// Why credentials were refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthError(pub String);

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AuthError {}

/// Checks the credentials a client presents in its hello.
pub trait Authenticator: Send + Sync {
    fn authenticate(&self, credentials: &[u8]) -> Result<Identity, AuthError>;
}

/// Lets every client in. For tests, local sockets, and servers that rely on
/// the network for access control.
#[derive(Clone, Copy, Debug, Default)]
pub struct AllowAll;

impl Authenticator for AllowAll {
    fn authenticate(&self, _credentials: &[u8]) -> Result<Identity, AuthError> {
        Ok(Identity::anonymous())
    }
}

/// Accepts clients that present one shared secret.
pub struct StaticToken {
    token: Vec<u8>,
}

impl StaticToken {
    pub fn new(token: impl Into<Vec<u8>>) -> Self {
        Self {
            token: token.into(),
        }
    }
}

impl fmt::Debug for StaticToken {
    /// Never prints the token.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StaticToken(<redacted>)")
    }
}

impl Authenticator for StaticToken {
    fn authenticate(&self, credentials: &[u8]) -> Result<Identity, AuthError> {
        // Compare every byte whatever the early bytes say, so the time taken
        // does not reveal how much of a guess was right.
        let mut diff = credentials.len() ^ self.token.len();
        for i in 0..credentials.len().max(self.token.len()) {
            let a = credentials.get(i).copied().unwrap_or(0);
            let b = self.token.get(i).copied().unwrap_or(0);
            diff |= usize::from(a ^ b);
        }
        if diff == 0 {
            Ok(Identity::new("shared-token", Kind::Shared))
        } else {
            Err(AuthError("invalid credentials".into()))
        }
    }
}

/// What a token file's lines start with, so a token is recognisable (and
/// scanners for leaked secrets can find it).
pub const TOKEN_PREFIX: &str = "gwt_";

/// The longest name an identity may have.
const MAX_NAME: usize = 64;

/// How often the file is checked for changes.
const RECHECK: Duration = Duration::from_secs(1);

fn hash_token(token: &[u8]) -> [u8; 32] {
    let mut hasher = blake3::Hasher::new_derive_key("graftwood token v1");
    hasher.update(token);
    hasher.finalize().into()
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '@' | ':'))
}

/// A freshly issued token: the secret to hand to its holder (shown once), and
/// the line to add to the token file.
pub struct NewToken {
    pub token: String,
    pub line: String,
}

/// Make a token for `name`. The file keeps only a hash, so a leaked file
/// reveals no token.
pub fn issue(name: &str, kind: Kind, expires_at_secs: Option<u64>) -> Result<NewToken, AuthError> {
    if !valid_name(name) {
        return Err(AuthError(format!(
            "{name:?} is not a valid name: use 1 to {MAX_NAME} letters, digits and . _ - @ :"
        )));
    }
    if !matches!(kind, Kind::Person | Kind::Job | Kind::Agent | Kind::Service) {
        return Err(AuthError(format!(
            "no token is issued for {}",
            kind.as_str()
        )));
    }
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|e| AuthError(format!("no randomness available: {e}")))?;
    let mut token = String::from(TOKEN_PREFIX);
    for b in bytes {
        token.push_str(&format!("{b:02x}"));
    }
    let mut line = format!(
        "{} {} {}",
        hex(&hash_token(token.as_bytes())),
        kind.as_str(),
        name
    );
    if let Some(at) = expires_at_secs {
        line.push_str(&format!(" expires={at}"));
    }
    Ok(NewToken { token, line })
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

struct Entry {
    identity: Identity,
    expires_at_secs: Option<u64>,
}

type Entries = HashMap<[u8; 32], Entry>;

/// Read a token file's text. One token per line:
/// `<hash> <kind> <name> [expires=<unix seconds>]`, with `#` comments.
fn parse(text: &str) -> Result<Entries, AuthError> {
    let mut entries = Entries::new();
    for (n, raw) in text.lines().enumerate() {
        let line = raw.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let bad = |why: &str| AuthError(format!("token file line {}: {why}", n + 1));
        let mut parts = line.split_whitespace();
        let (Some(hash), Some(kind), Some(name)) = (parts.next(), parts.next(), parts.next())
        else {
            return Err(bad("expected `<hash> <kind> <name>`"));
        };
        let mut digest = [0u8; 32];
        if hash.len() != 64
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || hash.bytes().any(|b| b.is_ascii_uppercase())
        {
            return Err(bad("the hash must be 64 lowercase hex digits"));
        }
        for (i, byte) in digest.iter_mut().enumerate() {
            *byte = u8::from_str_radix(&hash[2 * i..2 * i + 2], 16).expect("checked hex");
        }
        let kind = Kind::parse(kind)
            .ok_or_else(|| bad("the kind must be person, job, agent or service"))?;
        if !valid_name(name) {
            return Err(bad("the name has characters that are not allowed"));
        }
        let mut expires_at_secs = None;
        for extra in parts {
            match extra.strip_prefix("expires=").map(str::parse::<u64>) {
                Some(Ok(at)) if expires_at_secs.is_none() => expires_at_secs = Some(at),
                _ => return Err(bad(&format!("cannot read {extra:?}"))),
            }
        }
        let entry = Entry {
            identity: Identity::new(name, kind),
            expires_at_secs,
        };
        if entries.insert(digest, entry).is_some() {
            return Err(bad("this token appears twice"));
        }
    }
    Ok(entries)
}

struct Loaded {
    entries: Entries,
    stamp: Option<(SystemTime, u64)>,
    checked: Instant,
}

/// Accepts the tokens in a file, each tied to an identity and optionally
/// expiring. The file is read again when it changes (at most once a second),
/// so removing a line revokes that token without a restart. A change that
/// cannot be read is reported and the last good contents stay in force.
pub struct TokenAuth {
    path: PathBuf,
    clock: Box<dyn Fn() -> u64 + Send + Sync>,
    recheck: Duration,
    state: Mutex<Loaded>,
}

impl fmt::Debug for TokenAuth {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "TokenAuth({})", self.path.display())
    }
}

fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn stamp_of(path: &Path) -> Option<(SystemTime, u64)> {
    let meta = std::fs::metadata(path).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

impl TokenAuth {
    /// Read the file now. A file that is missing or malformed is an error, so
    /// a server never starts believing it has authentication it does not.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self, AuthError> {
        Self::open_with(path, Box::new(now_secs), RECHECK)
    }

    pub fn open_with(
        path: impl Into<PathBuf>,
        clock: Box<dyn Fn() -> u64 + Send + Sync>,
        recheck: Duration,
    ) -> Result<Self, AuthError> {
        let path = path.into();
        let stamp = stamp_of(&path);
        let text = std::fs::read_to_string(&path)
            .map_err(|e| AuthError(format!("cannot read token file {}: {e}", path.display())))?;
        let entries = parse(&text)?;
        Ok(Self {
            path,
            clock,
            recheck,
            state: Mutex::new(Loaded {
                entries,
                stamp,
                checked: Instant::now(),
            }),
        })
    }

    /// How many tokens are in force (expired ones included).
    pub fn len(&self) -> usize {
        self.state.lock().expect("token state").entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    fn refresh(&self, loaded: &mut Loaded) {
        if loaded.checked.elapsed() < self.recheck {
            return;
        }
        loaded.checked = Instant::now();
        let stamp = stamp_of(&self.path);
        if stamp == loaded.stamp {
            return;
        }
        loaded.stamp = stamp;
        match std::fs::read_to_string(&self.path)
            .map_err(|e| AuthError(e.to_string()))
            .and_then(|text| parse(&text))
        {
            Ok(entries) => {
                tracing::info!(tokens = entries.len(), "token file reloaded");
                loaded.entries = entries;
            }
            Err(err) => {
                tracing::error!(
                    "token file {} changed but cannot be used, keeping the previous contents: {err}",
                    self.path.display()
                );
            }
        }
    }
}

impl Authenticator for TokenAuth {
    fn authenticate(&self, credentials: &[u8]) -> Result<Identity, AuthError> {
        let mut loaded = self.state.lock().expect("token state");
        self.refresh(&mut loaded);
        // The lookup is by hash. A hash reveals nothing about the token, so
        // the time a lookup takes reveals nothing either.
        match loaded.entries.get(&hash_token(credentials)) {
            None => Err(AuthError("invalid credentials".into())),
            Some(entry) => match entry.expires_at_secs {
                Some(at) if (self.clock)() >= at => {
                    Err(AuthError("these credentials have expired".into()))
                }
                _ => Ok(entry.identity.clone()),
            },
        }
    }
}

/// Choose how to check credentials from what was configured: a file of
/// tokens, the one shared secret, or (with neither) nothing at all. Both is an
/// error, because it is unclear which should win.
pub fn authenticator(
    shared_token: Option<&str>,
    tokens_file: Option<&Path>,
) -> Result<std::sync::Arc<dyn Authenticator>, AuthError> {
    match (shared_token, tokens_file) {
        (Some(_), Some(_)) => Err(AuthError(
            "both GRAFTWOOD_TOKEN and auth.tokens are set: use one".into(),
        )),
        (Some(token), None) => Ok(std::sync::Arc::new(StaticToken::new(token.as_bytes()))),
        (None, Some(path)) => Ok(std::sync::Arc::new(TokenAuth::open(path)?)),
        (None, None) => Ok(std::sync::Arc::new(AllowAll)),
    }
}

/// Issue a token and add its line to `path`, creating the file if need be.
/// Returns the token, which is not stored anywhere else.
pub fn issue_to_file(
    path: &Path,
    name: &str,
    kind: Kind,
    expires_at_secs: Option<u64>,
) -> Result<String, AuthError> {
    use std::io::Write;
    let new = issue(name, kind, expires_at_secs)?;
    let io = |e: std::io::Error| AuthError(format!("cannot write {}: {e}", path.display()));
    let existing = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => String::new(),
        Err(e) => return Err(io(e)),
    };
    parse(&existing)?;
    let mut file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(path)
        .map_err(io)?;
    let lead = if existing.is_empty() || existing.ends_with('\n') {
        ""
    } else {
        "\n"
    };
    file.write_all(format!("{lead}{}\n", new.line).as_bytes())
        .map_err(io)?;
    Ok(new.token)
}

/// The current time, for computing an expiry.
pub fn unix_now() -> u64 {
    now_secs()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allow_all_allows_everything() {
        assert!(AllowAll.authenticate(b"").is_ok());
        assert!(AllowAll.authenticate(b"anything").is_ok());
    }

    #[test]
    fn a_static_token_must_match_exactly() {
        let auth = StaticToken::new("s3cret");
        assert!(auth.authenticate(b"s3cret").is_ok());
        for wrong in [
            &b""[..],
            b"s3cre",
            b"s3cret!",
            b"S3cret",
            b"s3creT",
            b"\0s3cret",
        ] {
            assert!(auth.authenticate(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn an_empty_token_still_requires_empty_credentials() {
        let auth = StaticToken::new("");
        assert!(auth.authenticate(b"").is_ok());
        assert!(auth.authenticate(b"x").is_err());
    }

    #[test]
    fn the_token_is_not_in_debug_output() {
        assert!(!format!("{:?}", StaticToken::new("hunter2")).contains("hunter2"));
    }
}

#[cfg(test)]
mod token_tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicU64, Ordering};

    fn file(lines: &[&str]) -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tokens");
        std::fs::write(&path, lines.join("\n")).unwrap();
        (dir, path)
    }

    #[test]
    fn issued_tokens_are_distinct_and_the_file_never_holds_them() {
        let a = issue("ci-1", Kind::Job, None).unwrap();
        let b = issue("ci-1", Kind::Job, None).unwrap();
        assert_ne!(a.token, b.token);
        assert!(a.token.starts_with(TOKEN_PREFIX));
        assert_eq!(a.token.len(), TOKEN_PREFIX.len() + 64);
        assert!(!a.line.contains(&a.token));
        assert!(a.line.ends_with(" job ci-1"));
    }

    #[test]
    fn names_and_kinds_are_checked_when_issuing() {
        for bad in ["", "has space", "new\nline", "x/y", &"n".repeat(65)] {
            assert!(issue(bad, Kind::Job, None).is_err(), "{bad:?}");
        }
        assert!(issue("a", Kind::Anonymous, None).is_err());
        assert!(issue("a", Kind::Shared, None).is_err());
        assert!(issue("a.b_c-d@e:f", Kind::Person, None).is_ok());
    }

    #[test]
    fn a_token_names_its_holder() {
        let alice = issue("alice", Kind::Person, None).unwrap();
        let bot = issue("agent-7", Kind::Agent, None).unwrap();
        let (_d, path) = file(&[
            "# who may connect",
            &alice.line,
            "",
            &format!("{} # note", bot.line),
        ]);
        let auth = TokenAuth::open(&path).unwrap();
        assert_eq!(auth.len(), 2);
        assert_eq!(
            auth.authenticate(alice.token.as_bytes()).unwrap(),
            Identity::new("alice", Kind::Person)
        );
        assert_eq!(
            auth.authenticate(bot.token.as_bytes()).unwrap().to_string(),
            "agent:agent-7"
        );
    }

    #[test]
    fn anything_else_is_refused_without_saying_why() {
        let alice = issue("alice", Kind::Person, None).unwrap();
        let (_d, path) = file(&[&alice.line]);
        let auth = TokenAuth::open(&path).unwrap();
        for wrong in [
            &b""[..],
            b"gwt_",
            alice.token.to_uppercase().as_bytes(),
            &alice.token.as_bytes()[..alice.token.len() - 1],
            // The hash itself is not the token.
            alice.line.split(' ').next().unwrap().as_bytes(),
        ] {
            assert_eq!(
                auth.authenticate(wrong).unwrap_err(),
                AuthError("invalid credentials".into())
            );
        }
    }

    #[test]
    fn a_token_expires_at_its_time() {
        let now = Arc::new(AtomicU64::new(100));
        let t = issue("tmp", Kind::Job, Some(200)).unwrap();
        let (_d, path) = file(&[&t.line]);
        let clock = Arc::clone(&now);
        let auth = TokenAuth::open_with(
            &path,
            Box::new(move || clock.load(Ordering::SeqCst)),
            RECHECK,
        )
        .unwrap();
        assert!(auth.authenticate(t.token.as_bytes()).is_ok());
        now.store(199, Ordering::SeqCst);
        assert!(auth.authenticate(t.token.as_bytes()).is_ok());
        now.store(200, Ordering::SeqCst);
        assert!(
            auth.authenticate(t.token.as_bytes())
                .unwrap_err()
                .0
                .contains("expired")
        );
    }

    #[test]
    fn removing_a_line_revokes_a_token_and_adding_one_admits_it() {
        let a = issue("a", Kind::Person, None).unwrap();
        let b = issue("b", Kind::Person, None).unwrap();
        let (_d, path) = file(&[&a.line]);
        let auth = TokenAuth::open_with(&path, Box::new(now_secs), Duration::ZERO).unwrap();
        assert!(auth.authenticate(b.token.as_bytes()).is_err());
        // A different length makes the change visible whatever the mtime grain.
        std::fs::write(&path, format!("{}\n{}\n", a.line, b.line)).unwrap();
        assert!(auth.authenticate(b.token.as_bytes()).is_ok());
        std::fs::write(&path, format!("{}\n", b.line)).unwrap();
        assert!(auth.authenticate(a.token.as_bytes()).is_err(), "revoked");
        assert!(auth.authenticate(b.token.as_bytes()).is_ok());
    }

    #[test]
    fn a_broken_edit_keeps_the_last_good_file_in_force() {
        let a = issue("a", Kind::Person, None).unwrap();
        let (_d, path) = file(&[&a.line]);
        let auth = TokenAuth::open_with(&path, Box::new(now_secs), Duration::ZERO).unwrap();
        std::fs::write(&path, "this is not a token file at all\n").unwrap();
        assert!(auth.authenticate(a.token.as_bytes()).is_ok());
        std::fs::remove_file(&path).unwrap();
        assert!(auth.authenticate(a.token.as_bytes()).is_ok());
    }

    #[test]
    fn issuing_into_a_file_adds_a_working_line_and_keeps_the_rest() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tokens");
        let first = issue_to_file(&path, "a", Kind::Person, None).unwrap();
        let second = issue_to_file(&path, "b", Kind::Job, Some(unix_now() + 60)).unwrap();
        let auth = TokenAuth::open(&path).unwrap();
        assert_eq!(auth.len(), 2);
        assert_eq!(auth.authenticate(first.as_bytes()).unwrap().name, "a");
        assert_eq!(
            auth.authenticate(second.as_bytes()).unwrap().kind,
            Kind::Job
        );
        // A file that does not parse is not appended to.
        std::fs::write(&path, "garbage").unwrap();
        assert!(issue_to_file(&path, "c", Kind::Job, None).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "garbage");
    }

    #[test]
    fn the_configured_method_is_chosen() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("t");
        let tok = issue_to_file(&path, "a", Kind::Person, None).unwrap();
        assert!(authenticator(None, None).unwrap().authenticate(b"").is_ok());
        assert!(
            authenticator(Some("x"), None)
                .unwrap()
                .authenticate(b"x")
                .is_ok()
        );
        assert!(
            authenticator(Some("x"), None)
                .unwrap()
                .authenticate(b"y")
                .is_err()
        );
        assert!(
            authenticator(None, Some(&path))
                .unwrap()
                .authenticate(tok.as_bytes())
                .is_ok()
        );
        assert!(authenticator(Some("x"), Some(&path)).is_err());
        assert!(authenticator(None, Some(&dir.path().join("missing"))).is_err());
    }

    #[test]
    fn a_bad_file_stops_startup_and_says_which_line() {
        let a = issue("a", Kind::Person, None).unwrap();
        let hash = a.line.split(' ').next().unwrap().to_owned();
        for (line, needle) in [
            ("nothing".to_owned(), "line 2"),
            (format!("{} robot x", hash), "kind"),
            (format!("{} job bad name", hash), "cannot read"),
            (format!("{} job x/y", hash), "name"),
            (format!("{} job x expires=soon", hash), "expires"),
            ("ABCDEF job x".to_owned(), "hash"),
            (format!("{} job x", hash), "twice"),
        ] {
            let (_d, path) = file(&[&a.line, &line]);
            let err = TokenAuth::open(&path).unwrap_err();
            assert!(err.0.contains(needle), "{line:?}: {err}");
        }
        assert!(TokenAuth::open("/nonexistent/tokens").is_err());
    }
}
