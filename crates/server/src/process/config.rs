//! The server process's configuration (task 3.20, ADR 0022).
//!
//! A TOML file describes everything but secrets. Secrets (the access token,
//! the S3 keys) come from the environment only, so the file can be kept in
//! version control and printed in bug reports. A few environment variables
//! also override file settings, so a container can be configured without a
//! file at all.

use std::collections::HashMap;
use std::fmt;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use graftwood_store::S3Config;
use serde::Deserialize;

use crate::Limits;
use crate::net::NetConfig;

#[derive(Debug)]
pub struct ConfigError(pub String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

fn err<T>(message: impl Into<String>) -> Result<T, ConfigError> {
    Err(ConfigError(message.into()))
}

/// The whole file. Unknown keys are errors, so a misspelt setting is noticed
/// rather than silently ignored.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub listen: Listen,
    pub tls: Option<Tls>,
    pub storage: Storage,
    pub limits: LimitsConfig,
    /// Rate limits and quotas per caller (ADR 0054). None by default.
    pub quota: graftwood_net::limiter::Quotas,
    /// Garbage collection (ADR 0055), run by `graftwood-server gc`.
    pub gc: GcConfig,
    pub log: Log,
    pub health: Health,
    pub derived: Derived,
    pub auth: Auth,
    pub events: Events,
    /// Questions asked before a ref moves (ADR 0051).
    pub gate: Vec<GateConfig>,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Listen {
    /// `host:port` for the TCP listener (TLS if `[tls]` is set).
    pub tcp: Option<String>,
    /// Path of a unix socket, created owner-only.
    pub unix: Option<PathBuf>,
    /// Serve plain, unauthenticated TCP on an address that is not loopback.
    /// Off by default, because it exposes the repository to the network.
    pub allow_insecure: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Auth {
    /// A file of hashed tokens, one per person, job, agent or tier (see
    /// `graftwood-server token`). It holds no secret, and is read again when it
    /// changes. Without it, `GRAFTWOOD_TOKEN` is the one shared secret.
    pub tokens: Option<PathBuf>,
    /// The permission policy (ADR 0048). Without one, every authenticated
    /// caller may do everything. With one, only what a rule allows.
    pub policy: Option<PathBuf>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tls {
    pub cert: PathBuf,
    pub key: PathBuf,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Storage {
    /// The SQLite database holding the changeset log, refs and trees.
    pub database: Option<PathBuf>,
    pub blobs: Option<Blobs>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase", deny_unknown_fields)]
pub enum Blobs {
    /// Blobs as files under a directory.
    Fs { path: PathBuf },
    /// Blobs in an S3-compatible bucket. The keys come from the environment:
    /// `GRAFTWOOD_S3_ACCESS_KEY`, `GRAFTWOOD_S3_SECRET_KEY` and optionally
    /// `GRAFTWOOD_S3_SESSION_TOKEN`.
    S3 {
        endpoint: String,
        bucket: String,
        region: String,
        #[serde(default)]
        path_style: bool,
        #[serde(default)]
        key_prefix: String,
    },
}

/// What `graftwood-server gc` keeps. Durations are whole days or hours.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct GcConfig {
    /// Work that was created and never landed is kept this many days.
    pub unlanded_retention_days: u64,
    /// A blob or tree nothing uses is kept this many hours after it was last
    /// written. Longer than a collection takes.
    pub grace_hours: u64,
    /// Stop, deleting nothing, past this many live trees and blobs.
    pub max_marked: usize,
}

impl Default for GcConfig {
    fn default() -> Self {
        Self {
            unlanded_retention_days: 14,
            grace_hours: 24,
            max_marked: 100_000_000,
        }
    }
}

/// Every number here has a safe default. Durations are whole seconds.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct LimitsConfig {
    pub max_connections: usize,
    pub handshake_timeout_secs: u64,
    pub idle_timeout_secs: u64,
    pub stall_timeout_secs: u64,
    pub shutdown_grace_secs: u64,
    /// After a shutdown signal, how long to report not ready (while still
    /// serving) before the listeners close, so load balancers stop sending
    /// work first. Zero closes at once.
    pub shutdown_delay_secs: u64,
    /// A request slower than this is logged as slow and counted, in
    /// milliseconds. Long polls are exempt.
    pub slow_request_ms: u64,
    /// Threads available to run requests, which is also the most requests
    /// (including long polls) in flight at once.
    pub max_blocking_threads: usize,
    /// The largest blob accepted, in bytes.
    pub max_blob_bytes: u64,
    /// How many times one landing starts over after losing a race for the
    /// ref before it reports contention.
    pub max_land_attempts: u32,
}

impl Default for LimitsConfig {
    fn default() -> Self {
        let net = NetConfig::default();
        Self {
            max_connections: net.max_connections,
            handshake_timeout_secs: net.handshake_timeout.as_secs(),
            idle_timeout_secs: net.idle_timeout.as_secs(),
            stall_timeout_secs: net.stall_timeout.as_secs(),
            shutdown_grace_secs: net.shutdown_grace.as_secs(),
            shutdown_delay_secs: 0,
            slow_request_ms: net.slow_request.as_millis() as u64,
            max_blocking_threads: 512,
            max_blob_bytes: Limits::default().max_blob_bytes,
            max_land_attempts: Limits::default().max_land_attempts,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Log {
    /// A level (`error`, `warn`, `info`, `debug`, `trace`) or a full filter
    /// such as `info,graftwood_server::net=debug`.
    pub level: String,
    /// `text` or `json`.
    pub format: String,
}

impl Default for Log {
    fn default() -> Self {
        Self {
            level: "info".into(),
            format: "text".into(),
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Derived {
    /// Derived-data types computed as each changeset is created, by kind
    /// name. Anything not listed is computed on demand or by
    /// `graftwood-server derive backfill`. The defaults are the two that make
    /// graph and path queries fast and are cheap to keep up to date. `blame`
    /// and `copies` read file contents, so they are off unless asked for.
    pub eager: Vec<String>,
}

impl Default for Derived {
    fn default() -> Self {
        Self {
            eager: vec!["skip-list".into(), "path-index".into()],
        }
    }
}

/// Telling other systems that refs moved (ADR 0050).
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Events {
    /// Where each webhook keeps its position and its dead-letter file.
    pub dir: Option<PathBuf>,
    pub webhook: Vec<WebhookConfig>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WebhookConfig {
    /// Names the webhook's state, so keep it stable. `a-z`, `0-9`, `-`, `_`.
    pub name: String,
    pub url: String,
    pub repo: String,
    /// Refs to report: `main`, `release/*`. All of them if empty.
    #[serde(default)]
    pub refs: Vec<String>,
    /// The name of the environment variable holding the signing secret. The
    /// secret itself is never in the file.
    pub secret_env: Option<String>,
    /// List the changed paths in the payload.
    #[serde(default)]
    pub paths: bool,
    /// `now` (the default) or `beginning`, for a webhook that has never run.
    #[serde(default = "now")]
    pub start: String,
    /// Seconds to keep retrying one update before setting it aside.
    pub give_up_after_secs: Option<u64>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GateConfig {
    /// Refs the gate covers: `release/*`, or a name. All of them if empty.
    #[serde(default)]
    pub refs: Vec<String>,
    /// Asked with a POST before a covered ref moves or is deleted: answer 2xx
    /// to allow, 403, 409 or 422 (with a reason in the body) to refuse.
    pub url: String,
    /// The name of the environment variable holding the signing secret.
    pub secret_env: Option<String>,
    /// Let moves through when the gate cannot be asked. Off by default.
    #[serde(default)]
    pub fail_open: bool,
    /// Seconds to wait for an answer.
    pub timeout_secs: Option<u64>,
}

fn now() -> String {
    "now".into()
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Health {
    /// `host:port` for the health endpoint, which answers `GET /healthz`.
    /// Off when unset.
    pub listen: Option<String>,
}

/// Where each secret comes from, resolved once at startup.
#[derive(Clone)]
pub struct Secrets {
    pub token: Option<String>,
    pub s3_access_key: Option<String>,
    pub s3_secret_key: Option<String>,
    pub s3_session_token: Option<String>,
    /// The environment, for secrets whose names the configuration chooses.
    env: HashMap<String, String>,
}

impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secrets(<redacted>)")
    }
}

impl Secrets {
    pub fn from_env(env: &HashMap<String, String>) -> Self {
        let get = |name: &str| env.get(name).filter(|v| !v.is_empty()).cloned();
        Self {
            token: get("GRAFTWOOD_TOKEN"),
            s3_access_key: get("GRAFTWOOD_S3_ACCESS_KEY"),
            s3_secret_key: get("GRAFTWOOD_S3_SECRET_KEY"),
            s3_session_token: get("GRAFTWOOD_S3_SESSION_TOKEN"),
            env: env.clone(),
        }
    }

    /// The value of a secret the configuration names.
    pub fn named(&self, variable: &str) -> Option<&str> {
        self.env
            .get(variable)
            .map(String::as_str)
            .filter(|v| !v.is_empty())
    }
}

impl Config {
    /// Read a config file. A missing file is an error: asking for a file and
    /// getting defaults would hide a typo in the path.
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| ConfigError(format!("cannot read {}: {e}", path.display())))?;
        Self::parse(&text).map_err(|e| ConfigError(format!("{}: {e}", path.display())))
    }

    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        toml::from_str(text).map_err(|e| ConfigError(e.to_string()))
    }

    /// Apply the environment's overrides.
    ///
    /// | Variable | Setting |
    /// |---|---|
    /// | `GRAFTWOOD_LISTEN_TCP` | `listen.tcp` |
    /// | `GRAFTWOOD_LISTEN_UNIX` | `listen.unix` |
    /// | `GRAFTWOOD_DATABASE` | `storage.database` |
    /// | `GRAFTWOOD_BLOBS_PATH` | `storage.blobs` as a filesystem store |
    /// | `GRAFTWOOD_HEALTH_LISTEN` | `health.listen` |
    /// | `GRAFTWOOD_LOG` | `log.level` |
    /// | `GRAFTWOOD_LOG_FORMAT` | `log.format` |
    pub fn apply_env(&mut self, env: &HashMap<String, String>) {
        let get = |name: &str| env.get(name).filter(|v| !v.is_empty()).cloned();
        if let Some(v) = get("GRAFTWOOD_LISTEN_TCP") {
            self.listen.tcp = Some(v);
        }
        if let Some(v) = get("GRAFTWOOD_LISTEN_UNIX") {
            self.listen.unix = Some(v.into());
        }
        if let Some(v) = get("GRAFTWOOD_DATABASE") {
            self.storage.database = Some(v.into());
        }
        if let Some(v) = get("GRAFTWOOD_BLOBS_PATH") {
            self.storage.blobs = Some(Blobs::Fs { path: v.into() });
        }
        if let Some(v) = get("GRAFTWOOD_HEALTH_LISTEN") {
            self.health.listen = Some(v);
        }
        if let Some(v) = get("GRAFTWOOD_LOG") {
            self.log.level = v;
        }
        if let Some(v) = get("GRAFTWOOD_LOG_FORMAT") {
            self.log.format = v;
        }
    }

    /// Check only what opening the stores needs, for commands that do not
    /// serve.
    pub fn validate_storage(&self, secrets: &Secrets) -> Result<(), ConfigError> {
        if self.storage.database.is_none() {
            return err("storage.database is required (the path of the SQLite database)");
        }
        match &self.storage.blobs {
            None => err("storage.blobs is required (kind = \"fs\" or \"s3\")"),
            Some(Blobs::S3 { .. })
                if secrets.s3_access_key.is_none() || secrets.s3_secret_key.is_none() =>
            {
                err(
                    "S3 storage needs GRAFTWOOD_S3_ACCESS_KEY and GRAFTWOOD_S3_SECRET_KEY in the environment",
                )
            }
            Some(_) => Ok(()),
        }
    }

    /// Check the whole configuration before anything is opened, so a mistake
    /// is one clear message at startup and not a failure later.
    fn validate_gates(&self, secrets: &Secrets) -> Result<(), ConfigError> {
        for (n, g) in self.gate.iter().enumerate() {
            let at = |why: String| ConfigError(format!("gate {} ({}): {why}", n + 1, g.url));
            if !(g.url.starts_with("http://") || g.url.starts_with("https://")) {
                return Err(at("url must start with http:// or https://".into()));
            }
            if g.url.starts_with("http://") && g.secret_env.is_none() {
                return Err(at(
                    "a plain http url needs a secret_env, or anyone on the path could answer for the gate".into(),
                ));
            }
            for r in &g.refs {
                graftwood_core::RepoPath::new(r.strip_suffix("/*").unwrap_or(r))
                    .map_err(|e| at(format!("ref {r:?}: {e}")))?;
            }
            if let Some(var) = &g.secret_env
                && secrets.named(var).is_none()
            {
                return Err(at(format!("the environment variable {var} is not set")));
            }
            if g.timeout_secs == Some(0) {
                return Err(at("timeout_secs must be positive".into()));
            }
        }
        Ok(())
    }

    fn validate_events(&self, secrets: &Secrets) -> Result<(), ConfigError> {
        if self.events.webhook.is_empty() {
            return Ok(());
        }
        if self.events.dir.is_none() {
            return err(
                "[[events.webhook]] needs events.dir, where each webhook keeps its position",
            );
        }
        let mut names = std::collections::HashSet::new();
        for (n, w) in self.events.webhook.iter().enumerate() {
            let at =
                |why: String| ConfigError(format!("events.webhook {} ({}): {why}", n + 1, w.name));
            let ok_name = !w.name.is_empty()
                && w.name.len() <= 64
                && w.name.bytes().all(|b| {
                    b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_'
                });
            if !ok_name {
                return Err(at("name must be 1 to 64 of a-z, 0-9, - and _".into()));
            }
            if !names.insert(w.name.clone()) {
                return Err(at("this name is used twice".into()));
            }
            if !(w.url.starts_with("http://") || w.url.starts_with("https://")) {
                return Err(at("url must start with http:// or https://".into()));
            }
            if w.url.starts_with("http://") && w.secret_env.is_none() {
                return Err(at(
                    "a plain http url needs a secret_env, or anyone on the path could forge events"
                        .into(),
                ));
            }
            graftwood_core::RepoId::new(&w.repo).map_err(|e| at(format!("repo: {e}")))?;
            for r in &w.refs {
                graftwood_core::RepoPath::new(r.strip_suffix("/*").unwrap_or(r))
                    .map_err(|e| at(format!("ref {r:?}: {e}")))?;
            }
            if !matches!(w.start.as_str(), "now" | "beginning") {
                return Err(at("start must be \"now\" or \"beginning\"".into()));
            }
            if let Some(var) = &w.secret_env
                && secrets.named(var).is_none()
            {
                return Err(at(format!("the environment variable {var} is not set")));
            }
            if w.give_up_after_secs == Some(0) {
                return Err(at("give_up_after_secs must be positive".into()));
            }
        }
        Ok(())
    }

    pub fn validate(&self, secrets: &Secrets) -> Result<(), ConfigError> {
        if self.listen.tcp.is_none() && self.listen.unix.is_none() {
            return err("nothing to listen on: set listen.tcp or listen.unix");
        }
        if self.storage.database.is_none() {
            return err("storage.database is required (the path of the SQLite database)");
        }
        match &self.storage.blobs {
            None => return err("storage.blobs is required (kind = \"fs\" or \"s3\")"),
            Some(Blobs::S3 { .. }) => {
                if secrets.s3_access_key.is_none() || secrets.s3_secret_key.is_none() {
                    return err(
                        "S3 storage needs GRAFTWOOD_S3_ACCESS_KEY and GRAFTWOOD_S3_SECRET_KEY \
                         in the environment",
                    );
                }
            }
            Some(Blobs::Fs { .. }) => {}
        }

        if let Some(addr) = &self.listen.tcp {
            let parsed: SocketAddr = addr.parse().map_err(|_| {
                ConfigError(format!(
                    "listen.tcp {addr:?} is not a host:port address (use an IP, not a name)"
                ))
            })?;
            let protected =
                self.tls.is_some() && (secrets.token.is_some() || self.auth.tokens.is_some());
            if !parsed.ip().is_loopback() && !protected && !self.listen.allow_insecure {
                return err(format!(
                    "listen.tcp {addr} is reachable from the network, but is not protected by both \
                     TLS ([tls]) and a token (GRAFTWOOD_TOKEN or auth.tokens). Set both, listen on loopback, or \
                     set listen.allow_insecure = true to accept the risk"
                ));
            }
        }
        if let Some(addr) = &self.health.listen {
            let parsed: SocketAddr = addr.parse().map_err(|_| {
                ConfigError(format!("health.listen {addr:?} is not a host:port address"))
            })?;
            if !parsed.ip().is_loopback() && !self.listen.allow_insecure {
                // The endpoint reveals nothing, but it is unauthenticated and
                // answers anyone, so it should stay on a trusted interface.
                tracing::warn!("health.listen {addr} is not on loopback");
            }
        }
        if secrets.token.is_some() && self.auth.tokens.is_some() {
            return err("both GRAFTWOOD_TOKEN and auth.tokens are set: use one");
        }
        if let Some(path) = &self.auth.tokens {
            graftwood_net::TokenAuth::open(path).map_err(|e| ConfigError(e.to_string()))?;
        }
        self.validate_events(secrets)?;
        self.validate_gates(secrets)?;
        if let Some(path) = &self.auth.policy {
            graftwood_access::PolicyFile::open(path).map_err(|e| ConfigError(e.to_string()))?;
            if secrets.token.is_none() && self.auth.tokens.is_none() {
                return err(
                    "auth.policy needs authentication (auth.tokens or GRAFTWOOD_TOKEN): \
                     without it every caller is anonymous",
                );
            }
        }
        if self.tls.is_some() && self.listen.tcp.is_none() {
            return err("[tls] is set but listen.tcp is not: TLS applies to the TCP listener");
        }
        for kind in &self.derived.eager {
            if !crate::derive::KINDS.contains(&kind.as_str()) {
                return err(format!(
                    "derived.eager names an unknown kind {kind:?}; the kinds are {}",
                    crate::derive::KINDS.join(", ")
                ));
            }
        }
        if !matches!(self.log.format.as_str(), "text" | "json") {
            return err(format!(
                "log.format {:?} must be \"text\" or \"json\"",
                self.log.format
            ));
        }
        let l = &self.limits;
        if l.max_connections == 0 || l.max_blocking_threads == 0 {
            return err(
                "limits.max_connections and limits.max_blocking_threads must be at least 1",
            );
        }
        if l.max_blocking_threads < 4 {
            return err("limits.max_blocking_threads must be at least 4");
        }
        for (name, value) in [
            ("handshake_timeout_secs", l.handshake_timeout_secs),
            ("idle_timeout_secs", l.idle_timeout_secs),
            ("stall_timeout_secs", l.stall_timeout_secs),
        ] {
            if value == 0 {
                return err(format!("limits.{name} must be at least 1"));
            }
        }
        if l.max_blob_bytes == 0 {
            return err("limits.max_blob_bytes must be at least 1");
        }
        self.quota.check().map_err(ConfigError)?;
        Ok(())
    }

    pub fn net_config(&self) -> NetConfig {
        let l = &self.limits;
        NetConfig {
            max_connections: l.max_connections,
            handshake_timeout: Duration::from_secs(l.handshake_timeout_secs),
            idle_timeout: Duration::from_secs(l.idle_timeout_secs),
            stall_timeout: Duration::from_secs(l.stall_timeout_secs),
            shutdown_grace: Duration::from_secs(l.shutdown_grace_secs),
            slow_request: Duration::from_millis(l.slow_request_ms),
            limiter: std::sync::Arc::new(graftwood_net::limiter::Limiter::new(self.quota.clone())),
            ..NetConfig::default()
        }
    }

    pub fn server_limits(&self) -> Limits {
        Limits {
            max_blob_bytes: self.limits.max_blob_bytes,
            max_land_attempts: self.limits.max_land_attempts,
            ..Limits::default()
        }
    }

    /// The S3 settings, if S3 is configured. Validated to have keys.
    pub fn s3_config(&self, secrets: &Secrets) -> Option<S3Config> {
        let Some(Blobs::S3 {
            endpoint,
            bucket,
            region,
            path_style,
            key_prefix,
        }) = &self.storage.blobs
        else {
            return None;
        };
        let mut config = S3Config::new(
            endpoint,
            bucket,
            region,
            secrets.s3_access_key.clone()?,
            secrets.s3_secret_key.clone()?,
        );
        config.path_style = *path_style;
        config.key_prefix = key_prefix.clone();
        config.session_token = secrets.s3_session_token.clone();
        Some(config)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secrets(token: bool) -> Secrets {
        Secrets {
            token: token.then(|| "t".to_owned()),
            s3_access_key: None,
            s3_secret_key: None,
            s3_session_token: None,
            env: HashMap::new(),
        }
    }

    fn base() -> Config {
        Config::parse(
            r#"
            [listen]
            tcp = "127.0.0.1:7878"
            [storage]
            database = "/data/meta.db"
            [storage.blobs]
            kind = "fs"
            path = "/data/blobs"
            "#,
        )
        .unwrap()
    }

    #[test]
    fn a_minimal_config_is_valid_and_gets_defaults() {
        let config = base();
        config.validate(&secrets(false)).unwrap();
        assert_eq!(config.log.level, "info");
        assert_eq!(
            config.limits.max_connections,
            NetConfig::default().max_connections
        );
    }

    #[test]
    fn a_full_config_parses() {
        let config = Config::parse(
            r#"
            [listen]
            tcp = "0.0.0.0:7878"
            unix = "/run/gw.sock"
            [tls]
            cert = "/c.pem"
            key = "/k.pem"
            [storage]
            database = "/d.db"
            [storage.blobs]
            kind = "s3"
            endpoint = "https://s3.example.com"
            bucket = "b"
            region = "r"
            path_style = true
            key_prefix = "gw/"
            [limits]
            max_connections = 10
            idle_timeout_secs = 5
            [log]
            level = "debug"
            format = "json"
            [health]
            listen = "127.0.0.1:8080"
            "#,
        )
        .unwrap();
        let mut s = secrets(true);
        s.s3_access_key = Some("a".into());
        s.s3_secret_key = Some("s".into());
        config.validate(&s).unwrap();
        let s3 = config.s3_config(&s).unwrap();
        assert!(s3.path_style);
        assert_eq!(s3.key_prefix, "gw/");
        assert_eq!(config.net_config().idle_timeout, Duration::from_secs(5));
    }

    #[test]
    fn unknown_keys_and_bad_syntax_are_errors() {
        assert!(Config::parse("[listen]\ntpc = \"x\"").is_err());
        assert!(Config::parse("surprise = 1").is_err());
        assert!(Config::parse("[storage.blobs]\nkind = \"tape\"").is_err());
        assert!(Config::parse("[[[").is_err());
    }

    #[test]
    fn missing_pieces_are_named() {
        let mut c = base();
        c.listen.tcp = None;
        assert!(
            c.validate(&secrets(false))
                .unwrap_err()
                .0
                .contains("listen")
        );
        let mut c = base();
        c.storage.database = None;
        assert!(
            c.validate(&secrets(false))
                .unwrap_err()
                .0
                .contains("database")
        );
        let mut c = base();
        c.storage.blobs = None;
        assert!(c.validate(&secrets(false)).unwrap_err().0.contains("blobs"));
    }

    #[test]
    fn s3_without_keys_is_refused() {
        let mut c = base();
        c.storage.blobs = Some(Blobs::S3 {
            endpoint: "http://x".into(),
            bucket: "b".into(),
            region: "r".into(),
            path_style: false,
            key_prefix: String::new(),
        });
        assert!(
            c.validate(&secrets(false))
                .unwrap_err()
                .0
                .contains("GRAFTWOOD_S3_ACCESS_KEY")
        );
    }

    #[test]
    fn exposing_the_server_needs_tls_and_a_token_or_explicit_consent() {
        let mut c = base();
        c.listen.tcp = Some("0.0.0.0:7878".into());
        assert!(
            c.validate(&secrets(true))
                .unwrap_err()
                .0
                .contains("allow_insecure")
        );
        assert!(c.validate(&secrets(false)).is_err());

        c.tls = Some(Tls {
            cert: "/c".into(),
            key: "/k".into(),
        });
        assert!(
            c.validate(&secrets(false)).is_err(),
            "TLS without a token is not enough"
        );
        c.validate(&secrets(true)).unwrap();

        c.tls = None;
        c.listen.allow_insecure = true;
        c.validate(&secrets(false)).unwrap();

        // Loopback needs no protection.
        let mut c = base();
        c.listen.tcp = Some("[::1]:7878".into());
        c.validate(&secrets(false)).unwrap();
    }

    #[test]
    fn host_names_and_bad_addresses_are_refused() {
        for bad in ["localhost:7878", "7878", "127.0.0.1", "1.2.3.4:notaport"] {
            let mut c = base();
            c.listen.tcp = Some(bad.into());
            assert!(c.validate(&secrets(false)).is_err(), "{bad}");
        }
    }

    #[test]
    fn nonsense_limits_are_refused() {
        let mut c = base();
        c.limits.max_connections = 0;
        assert!(c.validate(&secrets(false)).is_err());
        let mut c = base();
        c.limits.idle_timeout_secs = 0;
        assert!(c.validate(&secrets(false)).is_err());
        let mut c = base();
        c.limits.max_blocking_threads = 2;
        assert!(c.validate(&secrets(false)).is_err());
        let mut c = base();
        c.log.format = "xml".into();
        assert!(c.validate(&secrets(false)).is_err());
        let mut c = base();
        c.tls = Some(Tls {
            cert: "/c".into(),
            key: "/k".into(),
        });
        c.listen.tcp = None;
        c.listen.unix = Some("/s".into());
        assert!(c.validate(&secrets(false)).unwrap_err().0.contains("TLS"));
    }

    #[test]
    fn the_environment_overrides_the_file_and_empty_values_are_ignored() {
        let mut c = base();
        let env: HashMap<String, String> = [
            ("GRAFTWOOD_LISTEN_TCP", "127.0.0.1:9999"),
            ("GRAFTWOOD_DATABASE", "/other.db"),
            ("GRAFTWOOD_BLOBS_PATH", "/other-blobs"),
            ("GRAFTWOOD_LOG", "debug"),
            ("GRAFTWOOD_LOG_FORMAT", ""),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_owned(), v.to_owned()))
        .collect();
        c.apply_env(&env);
        assert_eq!(c.listen.tcp.as_deref(), Some("127.0.0.1:9999"));
        assert_eq!(c.storage.database.as_deref(), Some(Path::new("/other.db")));
        assert!(
            matches!(&c.storage.blobs, Some(Blobs::Fs { path }) if path == Path::new("/other-blobs"))
        );
        assert_eq!(c.log.level, "debug");
        assert_eq!(c.log.format, "text");
    }

    #[test]
    fn secrets_are_never_printed() {
        let env: HashMap<String, String> =
            [("GRAFTWOOD_TOKEN".to_owned(), "hunter2".to_owned())].into();
        let s = Secrets::from_env(&env);
        assert_eq!(s.token.as_deref(), Some("hunter2"));
        assert!(!format!("{s:?}").contains("hunter2"));
    }

    #[test]
    fn eager_derived_data_defaults_to_the_cheap_types_and_names_must_be_real() {
        let c = base();
        assert_eq!(c.derived.eager, ["skip-list", "path-index"]);
        let c = Config::parse("[derived]\neager = [\"blame\"]").unwrap();
        assert_eq!(c.derived.eager, ["blame"]);
        let mut c = base();
        c.derived.eager = vec!["nonsense".into()];
        assert!(
            c.validate(&secrets(false))
                .unwrap_err()
                .0
                .contains("nonsense")
        );
        c.derived.eager = vec![];
        c.validate(&secrets(false)).unwrap();
    }

    #[test]
    fn a_missing_file_is_an_error() {
        assert!(Config::load(Path::new("/definitely/not/here.toml")).is_err());
    }
}
