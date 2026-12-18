//! Telling CI that a ref moved (task 7.5, ADR 0050).
//!
//! A webhook watches one repository's ref-update log, which already exists for
//! pollers (`RefUpdates`), and POSTs each update that matches its filter to a
//! URL. Delivery is at least once and in order: the next update is not sent
//! until the one before it was accepted, a failed delivery is retried with a
//! growing pause, and the position reached is written to disk after every
//! update so a restart neither repeats what was delivered nor skips what was
//! not. Each delivery carries a signature over its body, made with a secret
//! only the sender and the receiver know, and an ID that stays the same across
//! retries so a receiver can ignore duplicates.

use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use graftwood_core::{RefUpdate, RepoId};
use graftwood_store::{BlobStore, MetaStore};
use serde_json::json;

use crate::Server;

/// The version of the webhook and gate payloads. Fields may be added within
/// a version; one is never removed or changed in meaning without a new
/// version (ADR 0052).
pub const PAYLOAD_VERSION: u32 = 1;

/// One endpoint to tell.
#[derive(Clone)]
pub struct Webhook {
    /// Names the state file, so it must stay the same across restarts.
    pub name: String,
    pub url: String,
    pub repo: RepoId,
    /// Refs to report: `main`, or `release/*`. Empty means every ref.
    pub refs: Vec<String>,
    /// Signs each body. Without it deliveries are unsigned.
    pub secret: Option<Vec<u8>>,
    /// List the paths a changeset changed in the payload. Webhooks are sent
    /// by the server and bypass permissions, so this is off unless asked for.
    pub paths: bool,
    /// Start with the oldest update instead of the next one. Only for a
    /// webhook that has never run.
    pub from_beginning: bool,
}

impl std::fmt::Debug for Webhook {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Webhook")
            .field("name", &self.name)
            .field("url", &self.url)
            .field("repo", &self.repo)
            .field("secret", &self.secret.as_ref().map(|_| "<redacted>"))
            .finish_non_exhaustive()
    }
}

/// How patient delivery is.
#[derive(Clone, Copy, Debug)]
pub struct Timing {
    pub first_pause: Duration,
    pub longest_pause: Duration,
    /// How long one update is retried before it is set aside in the
    /// dead-letter file and delivery moves on.
    pub give_up_after: Duration,
    pub request_timeout: Duration,
}

impl Default for Timing {
    fn default() -> Self {
        Self {
            first_pause: Duration::from_secs(1),
            longest_pause: Duration::from_secs(300),
            give_up_after: Duration::from_secs(24 * 3600),
            request_timeout: Duration::from_secs(10),
        }
    }
}

/// What has happened, for the log and for tests.
#[derive(Default)]
pub struct Stats {
    pub delivered: AtomicU64,
    pub skipped: AtomicU64,
    pub failed_attempts: AtomicU64,
    pub dead: AtomicU64,
    /// The last update dealt with.
    pub cursor: AtomicU64,
}

/// A running webhook. Dropping it stops it.
pub struct Running {
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
    pub stats: Arc<Stats>,
}

impl Running {
    pub fn stop(mut self) {
        self.shut();
    }

    fn shut(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Running {
    fn drop(&mut self) {
        self.shut();
    }
}

pub(crate) fn matches(patterns: &[String], name: &str) -> bool {
    patterns.is_empty()
        || patterns.iter().any(|p| match p.strip_suffix("/*") {
            Some(prefix) => name
                .strip_prefix(prefix)
                .is_some_and(|r| r.starts_with('/')),
            None => p == "*" || p == name,
        })
}

pub(crate) fn sign(secret: &[u8], body: &[u8]) -> String {
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
    let tag = ring::hmac::sign(&key, body);
    let hex: String = tag.as_ref().iter().map(|b| format!("{b:02x}")).collect();
    format!("sha256={hex}")
}

/// Check a delivery the way a receiver should: the signature header against
/// the body, in constant time.
pub fn verify(secret: &[u8], body: &[u8], header: &str) -> bool {
    let Some(hex) = header.strip_prefix("sha256=") else {
        return false;
    };
    if hex.len() != 64 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
        return false;
    }
    let tag: Vec<u8> = (0..32)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("checked hex"))
        .collect();
    let key = ring::hmac::Key::new(ring::hmac::HMAC_SHA256, secret);
    ring::hmac::verify(&key, body, &tag).is_ok()
}

fn state_file(dir: &Path, name: &str) -> PathBuf {
    dir.join(format!("{name}.state"))
}

fn read_cursor(path: &Path) -> Option<u64> {
    let text = std::fs::read_to_string(path).ok()?;
    let mut lines = text.lines();
    if lines.next()? != "graftwood-webhook-state 1" {
        return None;
    }
    lines.next()?.strip_prefix("seq ")?.parse().ok()
}

fn write_cursor(path: &Path, seq: u64) -> std::io::Result<()> {
    let tmp = path.with_extension("state.tmp");
    {
        let mut f = std::fs::File::create(&tmp)?;
        write!(f, "graftwood-webhook-state 1\nseq {seq}\n")?;
        f.sync_all()?;
    }
    std::fs::rename(&tmp, path)
}

/// Where to send a request: a seam so the loop can be tested without sockets,
/// though the tests that matter use a real receiver.
pub trait Sender: Send + Sync {
    /// POST `body`, returning the HTTP status and the start of the answer, or
    /// why no answer came back.
    fn post(&self, url: &str, headers: &[(&str, String)], body: &[u8]) -> Result<Answer, String>;
}

/// What a receiver said.
#[derive(Clone, Debug)]
pub struct Answer {
    pub status: u16,
    /// The first part of the body, enough for a reason.
    pub body: String,
}

pub struct HttpSender {
    agent: ureq::Agent,
}

impl HttpSender {
    pub fn new(timeout: Duration) -> Self {
        Self {
            agent: ureq::Agent::new_with_config(
                ureq::Agent::config_builder()
                    .http_status_as_error(false)
                    // A receiver that redirects is misconfigured: following
                    // it would send a signed body somewhere nobody chose.
                    .max_redirects(0)
                    .timeout_global(Some(timeout))
                    .build(),
            ),
        }
    }
}

impl Sender for HttpSender {
    fn post(&self, url: &str, headers: &[(&str, String)], body: &[u8]) -> Result<Answer, String> {
        let mut request = self.agent.post(url);
        for (name, value) in headers {
            request = request.header(*name, value.as_str());
        }
        match request.send(body) {
            Ok(mut response) => {
                let status = response.status().as_u16();
                let body = response
                    .body_mut()
                    .with_config()
                    .limit(2048)
                    .read_to_string()
                    .unwrap_or_default();
                Ok(Answer { status, body })
            }
            Err(e) => Err(e.to_string()),
        }
    }
}

/// Start delivering. `dir` holds the position and the dead-letter file.
pub fn start<B, M>(
    server: Arc<Server<B, M>>,
    hook: Webhook,
    dir: &Path,
    sender: Arc<dyn Sender>,
    timing: Timing,
) -> std::io::Result<Running>
where
    B: BlobStore + 'static,
    M: MetaStore + 'static,
{
    std::fs::create_dir_all(dir)?;
    let state = state_file(dir, &hook.name);
    let dead = dir.join(format!("{}.dead", hook.name));
    let stats = Arc::new(Stats::default());
    let mut cursor = match read_cursor(&state) {
        Some(seq) => seq,
        None => {
            let seq = if hook.from_beginning {
                0
            } else {
                latest(&server, &hook.repo).map_err(std::io::Error::other)?
            };
            write_cursor(&state, seq)?;
            seq
        }
    };
    stats.cursor.store(cursor, Ordering::SeqCst);
    let stop = Arc::new(AtomicBool::new(false));
    let worker = Worker {
        server,
        hook,
        sender,
        timing,
        stats: Arc::clone(&stats),
        stop: Arc::clone(&stop),
        state,
        dead,
    };
    let thread = std::thread::Builder::new()
        .name("webhook".into())
        .spawn(move || worker.run(&mut cursor))?;
    Ok(Running {
        stop,
        thread: Some(thread),
        stats,
    })
}

fn latest<B: BlobStore, M: MetaStore>(server: &Server<B, M>, repo: &RepoId) -> Result<u64, String> {
    let mut after = 0;
    loop {
        let page = server
            .ref_updates(repo, after, 1000)
            .map_err(|e| e.to_string())?;
        match page.last() {
            Some(last) => after = last.seq,
            None => return Ok(after),
        }
    }
}

struct Worker<B, M> {
    server: Arc<Server<B, M>>,
    hook: Webhook,
    sender: Arc<dyn Sender>,
    timing: Timing,
    stats: Arc<Stats>,
    stop: Arc<AtomicBool>,
    state: PathBuf,
    dead: PathBuf,
}

impl<B: BlobStore + 'static, M: MetaStore + 'static> Worker<B, M> {
    fn run(&self, cursor: &mut u64) {
        let repo = &self.hook.repo;
        while !self.stop.load(Ordering::SeqCst) {
            let updates = match self.server.wait_for_ref_updates(
                repo,
                *cursor,
                100,
                Duration::from_millis(500),
            ) {
                Ok(updates) => updates,
                Err(e) => {
                    tracing::error!(webhook = %self.hook.name, "cannot read ref updates: {e}");
                    self.pause(Duration::from_secs(1));
                    continue;
                }
            };
            for update in updates {
                if self.stop.load(Ordering::SeqCst) {
                    return;
                }
                if matches(&self.hook.refs, update.name.as_str()) {
                    if !self.deliver(&update) {
                        return; // stopped while retrying: leave the cursor where it is
                    }
                } else {
                    self.stats.skipped.fetch_add(1, Ordering::Relaxed);
                }
                *cursor = update.seq;
                self.stats.cursor.store(update.seq, Ordering::SeqCst);
                if let Err(e) = write_cursor(&self.state, update.seq) {
                    // Delivery can go on, at the cost of repeating updates
                    // after a restart, which receivers must tolerate anyway.
                    tracing::error!(webhook = %self.hook.name, "cannot save the position: {e}");
                }
            }
        }
    }

    /// Sleep, but wake to stop.
    fn pause(&self, total: Duration) {
        let until = Instant::now() + total;
        while Instant::now() < until && !self.stop.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(20).min(total));
        }
    }

    fn payload(&self, update: &RefUpdate) -> (&'static str, Vec<u8>) {
        let event = match (&update.old, &update.new) {
            (None, _) => "ref.created",
            (_, None) => "ref.deleted",
            _ => "ref.moved",
        };
        let changeset = update.new.as_ref().and_then(|id| {
            use graftwood_proto::ObjectService as _;
            let cs = self.server.get_changeset(&self.hook.repo, id).ok()??;
            let mut v = json!({
                "id": id.to_hex(),
                "author": cs.author(),
                "message": cs.message(),
                "timestamp": cs.timestamp_secs(),
                "parents": cs.parents().iter().map(|p| p.to_hex()).collect::<Vec<_>>(),
                "changes": cs.changes().len(),
            });
            if self.hook.paths {
                const MAX_PATHS: usize = 200;
                v["paths"] = json!(
                    cs.changes()
                        .iter()
                        .take(MAX_PATHS)
                        .map(|c| c.path().as_str())
                        .collect::<Vec<_>>()
                );
                v["paths_truncated"] = json!(cs.changes().len() > MAX_PATHS);
            }
            Some(v)
        });
        let body = json!({
            "version": PAYLOAD_VERSION,
            "event": event,
            "repo": self.hook.repo.as_str(),
            "ref": update.name.as_str(),
            "seq": update.seq,
            "old": update.old.as_ref().map(|i| i.to_hex()),
            "new": update.new.as_ref().map(|i| i.to_hex()),
            "changeset": changeset,
        });
        (
            event,
            serde_json::to_vec(&body).expect("JSON values serialize"),
        )
    }

    /// Send one update until it is accepted. Returns false if stopped first.
    fn deliver(&self, update: &RefUpdate) -> bool {
        let (event, body) = self.payload(update);
        let delivery = format!("{}/{}", self.hook.repo, update.seq);
        let mut headers = vec![
            ("Content-Type", "application/json".to_owned()),
            (
                "User-Agent",
                format!("graftwood-webhook/{}", env!("CARGO_PKG_VERSION")),
            ),
            ("X-Graftwood-Event", event.to_owned()),
            ("X-Graftwood-Delivery", delivery.clone()),
        ];
        if let Some(secret) = &self.hook.secret {
            headers.push(("X-Graftwood-Signature", sign(secret, &body)));
        }
        let started = Instant::now();
        let mut pause = self.timing.first_pause;
        let mut attempt = 0u32;
        loop {
            attempt += 1;
            let why = match self.sender.post(&self.hook.url, &headers, &body) {
                Ok(Answer { status, .. }) if (200..300).contains(&status) => {
                    self.stats.delivered.fetch_add(1, Ordering::Relaxed);
                    tracing::info!(webhook = %self.hook.name, %delivery, attempt, "delivered");
                    return true;
                }
                Ok(Answer { status, .. }) => format!("the receiver answered {status}"),
                Err(e) => e,
            };
            self.stats.failed_attempts.fetch_add(1, Ordering::Relaxed);
            tracing::warn!(webhook = %self.hook.name, %delivery, attempt, "not delivered: {why}");
            if started.elapsed() >= self.timing.give_up_after {
                self.set_aside(update, &body, &why);
                return true;
            }
            self.pause(pause);
            if self.stop.load(Ordering::SeqCst) {
                return false;
            }
            pause = (pause * 2).min(self.timing.longest_pause);
        }
    }

    /// Keep an update that could not be delivered, so it is not lost.
    fn set_aside(&self, update: &RefUpdate, body: &[u8], why: &str) {
        tracing::error!(
            webhook = %self.hook.name,
            seq = update.seq,
            "giving up on this update, which is saved in {}: {why}",
            self.dead.display()
        );
        let line = json!({
            "seq": update.seq,
            "reason": why,
            "body": String::from_utf8_lossy(body),
        });
        let result = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.dead)
            .and_then(|mut f| writeln!(f, "{line}"));
        if let Err(e) = result {
            tracing::error!(webhook = %self.hook.name, "cannot write {}: {e}", self.dead.display());
        }
        self.stats.dead.fetch_add(1, Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ref_patterns() {
        let p = |l: &[&str]| l.iter().map(|s| (*s).to_owned()).collect::<Vec<_>>();
        assert!(matches(&[], "anything"));
        assert!(matches(&p(&["main"]), "main"));
        assert!(!matches(&p(&["main"]), "main2"));
        assert!(matches(&p(&["release/*"]), "release/1.0"));
        assert!(matches(&p(&["release/*"]), "release/a/b"));
        assert!(!matches(&p(&["release/*"]), "release"));
        assert!(!matches(&p(&["release/*"]), "releases/1"));
        assert!(matches(&p(&["*"]), "x"));
        assert!(matches(&p(&["main", "release/*"]), "release/2"));
    }

    #[test]
    fn signatures_verify_and_only_for_the_right_body_and_secret() {
        let sig = sign(b"s3cret", b"{\"a\":1}");
        assert!(sig.starts_with("sha256=") && sig.len() == 7 + 64);
        assert!(verify(b"s3cret", b"{\"a\":1}", &sig));
        assert!(!verify(b"s3cret", b"{\"a\":2}", &sig));
        assert!(!verify(b"other", b"{\"a\":1}", &sig));
        for bad in ["", "sha256=", "sha256=zz", "md5=00", &sig.to_uppercase()] {
            assert!(!verify(b"s3cret", b"{\"a\":1}", bad), "{bad}");
        }
        // The known HMAC-SHA256 test vector (RFC 4231, case 2).
        assert_eq!(
            sign(b"Jefe", b"what do ya want for nothing?"),
            "sha256=5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
    }

    #[test]
    fn the_position_file_round_trips_and_rejects_junk() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.state");
        assert_eq!(read_cursor(&path), None);
        write_cursor(&path, 42).unwrap();
        assert_eq!(read_cursor(&path), Some(42));
        std::fs::write(&path, "garbage").unwrap();
        assert_eq!(read_cursor(&path), None);
        std::fs::write(&path, "graftwood-webhook-state 1\nseq nope\n").unwrap();
        assert_eq!(read_cursor(&path), None);
    }
}
