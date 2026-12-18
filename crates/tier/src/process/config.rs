//! Configuration of a cache or daemon process (ADR 0043).
//!
//! A TOML file for settings, the environment for secrets, and unknown keys are
//! errors, as for the server (ADR 0022).

use std::collections::HashMap;
use std::fmt;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use graftwood_client::config::ServerAddr;
use graftwood_net::NetConfig;
use serde::Deserialize;

use crate::role::Role;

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

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Config {
    pub listen: Listen,
    pub tls: Option<Tls>,
    pub upstream: Upstream,
    pub store: Store,
    pub warm: Warm,
    pub limits: Limits,
    /// Rate limits and quotas per caller (ADR 0054). None by default.
    pub quota: graftwood_net::limiter::Quotas,
    pub log: Log,
    pub health: Health,
    pub auth: Auth,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Listen {
    pub tcp: Option<String>,
    pub unix: Option<PathBuf>,
    pub allow_insecure: bool,
}

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Auth {
    /// A file of hashed tokens naming who may connect to this tier (see
    /// `graftwood-server token`). Without it, `GRAFTWOOD_TOKEN` is the one
    /// shared secret.
    pub tokens: Option<PathBuf>,
    /// The permission policy (ADR 0048), the same file the server uses. A
    /// tier with one serves only callers who may read a whole repository.
    pub policy: Option<PathBuf>,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tls {
    pub cert: PathBuf,
    pub key: PathBuf,
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Upstream {
    /// The tier above: `host:port`, `tls://host:port` or `unix:/path`.
    pub address: Option<String>,
    /// PEM certificate authorities to trust for a `tls://` upstream.
    pub ca: Option<PathBuf>,
    pub max_connections: usize,
    pub timeout_secs: u64,
    pub attempts: u32,
    /// The most fetches from the tier above under way at once. Beyond that,
    /// requests are refused as unavailable instead of queueing without limit.
    pub max_in_flight: usize,
}

impl Default for Upstream {
    fn default() -> Self {
        Self {
            address: None,
            ca: None,
            max_connections: 16,
            timeout_secs: 30,
            attempts: 3,
            max_in_flight: 256,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Store {
    /// A cache keeps its objects in memory, up to this many mebibytes.
    pub memory_mb: u64,
    /// How long a note that an object does not exist is believed.
    pub absent_ttl_secs: u64,
    /// A daemon keeps trees and blobs in this directory (required for a
    /// daemon, unused by a cache). `memory_mb` then bounds only its small
    /// objects.
    pub dir: Option<PathBuf>,
    /// The most mebibytes of trees and blobs a daemon keeps on disk.
    pub disk_mb: u64,
}

impl Default for Store {
    fn default() -> Self {
        Self {
            memory_mb: 1024,
            absent_ttl_secs: 5,
            dir: None,
            disk_mb: 10 * 1024,
        }
    }
}

/// A daemon's warm start (ADR 0044).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Warm {
    pub enabled: bool,
    /// Where the snapshot of recently read revisions is kept. Defaults to
    /// `snapshot` inside `store.dir`. Put one here before a node starts to
    /// have it warm from the beginning.
    pub snapshot: Option<PathBuf>,
    /// How often the snapshot is rewritten and the store re-warmed.
    pub refresh_secs: u64,
    /// How many recent revisions the snapshot holds.
    pub roots: usize,
    /// How many mebibytes of blobs to fetch ahead of need. Trees are always
    /// fetched in full.
    pub blob_mb: u64,
}

impl Default for Warm {
    fn default() -> Self {
        Self {
            enabled: true,
            snapshot: None,
            refresh_secs: 300,
            roots: 8,
            blob_mb: 256,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    pub max_connections: usize,
    pub idle_timeout_secs: u64,
    pub shutdown_grace_secs: u64,
    /// After a shutdown signal, how long to report not ready (while still
    /// serving) before the listeners close. Zero closes at once.
    pub shutdown_delay_secs: u64,
    /// A request slower than this is logged as slow and counted, in
    /// milliseconds.
    pub slow_request_ms: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            max_connections: 4096,
            idle_timeout_secs: 300,
            shutdown_grace_secs: 30,
            shutdown_delay_secs: 0,
            slow_request_ms: 1000,
        }
    }
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Log {
    pub level: String,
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

#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Health {
    /// `host:port` for `GET /healthz` and `GET /metrics`. Off when unset.
    pub listen: Option<String>,
}

#[derive(Clone)]
pub struct Secrets {
    /// What clients of this tier must present, if anything.
    pub token: Option<String>,
    /// What this tier presents to the one above.
    pub upstream_token: Option<String>,
}

impl fmt::Debug for Secrets {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secrets(<redacted>)")
    }
}

impl Secrets {
    pub fn from_env(env: &HashMap<String, String>) -> Self {
        let get = |n: &str| env.get(n).filter(|v| !v.is_empty()).cloned();
        Self {
            token: get("GRAFTWOOD_TOKEN"),
            upstream_token: get("GRAFTWOOD_UPSTREAM_TOKEN"),
        }
    }
}

impl Config {
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        toml::from_str(text).map_err(|e| ConfigError(e.to_string()))
    }

    pub fn load(path: &std::path::Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| ConfigError(format!("cannot read {}: {e}", path.display())))?;
        Self::parse(&text).map_err(|e| ConfigError(format!("{}: {e}", path.display())))
    }

    /// `GRAFTWOOD_LISTEN_TCP`, `GRAFTWOOD_LISTEN_UNIX`, `GRAFTWOOD_UPSTREAM`,
    /// `GRAFTWOOD_STORE_DIR`, `GRAFTWOOD_HEALTH_LISTEN`, `GRAFTWOOD_LOG` and `GRAFTWOOD_LOG_FORMAT`
    /// override the file.
    pub fn apply_env(&mut self, env: &HashMap<String, String>) {
        let get = |n: &str| env.get(n).filter(|v| !v.is_empty()).cloned();
        if let Some(v) = get("GRAFTWOOD_LISTEN_TCP") {
            self.listen.tcp = Some(v);
        }
        if let Some(v) = get("GRAFTWOOD_LISTEN_UNIX") {
            self.listen.unix = Some(v.into());
        }
        if let Some(v) = get("GRAFTWOOD_UPSTREAM") {
            self.upstream.address = Some(v);
        }
        if let Some(v) = get("GRAFTWOOD_STORE_DIR") {
            self.store.dir = Some(v.into());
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

    pub fn validate(&self, role: Role, secrets: &Secrets) -> Result<(), ConfigError> {
        if role == Role::Server {
            return err("this configuration is for a cache or a daemon");
        }
        if self.listen.tcp.is_none() && self.listen.unix.is_none() {
            return err("nothing to listen on: set listen.tcp or listen.unix");
        }
        self.quota.check().map_err(ConfigError)?;
        let Some(upstream) = &self.upstream.address else {
            return err(format!(
                "a {role} needs the tier above it: set upstream.address to a {} (a {role} talks only to a {})",
                role.upstream().map_or("tier", Role::name),
                role.upstream().map_or("tier", Role::name),
            ));
        };
        ServerAddr::parse(upstream).map_err(|e| ConfigError(format!("upstream.address: {e}")))?;
        if upstream.starts_with("tls://") && self.upstream.ca.is_none() {
            return err(
                "a tls:// upstream needs upstream.ca, a PEM file of trusted certificate authorities",
            );
        }
        if let Some(addr) = &self.listen.tcp {
            let parsed: SocketAddr = addr.parse().map_err(|_| {
                ConfigError(format!(
                    "listen.tcp {addr:?} is not a host:port address (use an IP)"
                ))
            })?;
            let protected =
                self.tls.is_some() && (secrets.token.is_some() || self.auth.tokens.is_some());
            if !parsed.ip().is_loopback() && !protected && !self.listen.allow_insecure {
                return err(format!(
                    "listen.tcp {addr} is reachable from the network but is not protected by both TLS and a token \
                     (GRAFTWOOD_TOKEN or auth.tokens). Set both, listen on loopback, or set listen.allow_insecure = true"
                ));
            }
        }
        if secrets.token.is_some() && self.auth.tokens.is_some() {
            return err("both GRAFTWOOD_TOKEN and auth.tokens are set: use one");
        }
        if let Some(path) = &self.auth.tokens {
            graftwood_net::TokenAuth::open(path).map_err(|e| ConfigError(e.to_string()))?;
        }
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
            return err("[tls] is set but listen.tcp is not");
        }
        if let Some(addr) = &self.health.listen {
            addr.parse::<SocketAddr>().map_err(|_| {
                ConfigError(format!("health.listen {addr:?} is not a host:port address"))
            })?;
        }
        if !matches!(self.log.format.as_str(), "text" | "json") {
            return err(format!(
                "log.format {:?} must be \"text\" or \"json\"",
                self.log.format
            ));
        }
        if role == Role::Daemon && self.store.dir.is_none() {
            return err("a daemon keeps objects on disk: set store.dir to a directory");
        }
        if self.warm.refresh_secs == 0 || self.warm.roots == 0 {
            return err("warm.refresh_secs and warm.roots must be at least 1");
        }
        if self.store.memory_mb == 0
            || self.store.disk_mb == 0
            || self.limits.max_connections == 0
            || self.upstream.max_connections == 0
            || self.upstream.attempts == 0
        {
            return err(
                "store.memory_mb, store.disk_mb, limits.max_connections, upstream.max_connections and upstream.attempts must be at least 1",
            );
        }
        Ok(())
    }

    pub fn net_config(&self, role: Role) -> NetConfig {
        NetConfig {
            max_connections: self.limits.max_connections,
            idle_timeout: Duration::from_secs(self.limits.idle_timeout_secs.max(1)),
            shutdown_grace: Duration::from_secs(self.limits.shutdown_grace_secs),
            slow_request: Duration::from_millis(self.limits.slow_request_ms),
            limiter: std::sync::Arc::new(graftwood_net::limiter::Limiter::new(self.quota.clone())),
            server_name: role.announcement(),
            ..NetConfig::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn base() -> Config {
        Config::parse(
            "[listen]\ntcp = \"127.0.0.1:7880\"\n[upstream]\naddress = \"127.0.0.1:7878\"\n",
        )
        .unwrap()
    }

    fn secrets(token: bool) -> Secrets {
        Secrets {
            token: token.then(|| "t".into()),
            upstream_token: None,
        }
    }

    #[test]
    fn a_minimal_config_is_valid_for_a_cache_and_a_daemon() {
        base().validate(Role::Cache, &secrets(false)).unwrap();
        let mut daemon = base();
        assert!(
            daemon
                .validate(Role::Daemon, &secrets(false))
                .unwrap_err()
                .0
                .contains("store.dir")
        );
        daemon.store.dir = Some("/var/cache/graftwood".into());
        daemon.validate(Role::Daemon, &secrets(false)).unwrap();
        assert!(base().validate(Role::Server, &secrets(false)).is_err());
    }

    #[test]
    fn the_upstream_is_required_and_the_message_names_the_right_tier() {
        let mut c = base();
        c.upstream.address = None;
        assert!(
            c.validate(Role::Cache, &secrets(false))
                .unwrap_err()
                .0
                .contains("talks only to a server")
        );
        assert!(
            c.validate(Role::Daemon, &secrets(false))
                .unwrap_err()
                .0
                .contains("talks only to a cache")
        );
    }

    #[test]
    fn mistakes_are_reported() {
        assert!(Config::parse("surprise = 1").is_err());
        let mut c = base();
        c.listen.tcp = None;
        assert!(
            c.validate(Role::Cache, &secrets(false))
                .unwrap_err()
                .0
                .contains("nothing to listen on")
        );
        let mut c = base();
        c.upstream.address = Some("tls://example.com:443".into());
        assert!(
            c.validate(Role::Cache, &secrets(false))
                .unwrap_err()
                .0
                .contains("upstream.ca")
        );
        let mut c = base();
        c.upstream.address = Some("nonsense".into());
        assert!(c.validate(Role::Cache, &secrets(false)).is_err());
        let mut c = base();
        c.store.memory_mb = 0;
        assert!(c.validate(Role::Cache, &secrets(false)).is_err());
    }

    #[test]
    fn exposing_a_tier_needs_tls_and_a_token_or_consent() {
        let mut c = base();
        c.listen.tcp = Some("0.0.0.0:7880".into());
        assert!(
            c.validate(Role::Cache, &secrets(true))
                .unwrap_err()
                .0
                .contains("allow_insecure")
        );
        c.listen.allow_insecure = true;
        c.validate(Role::Cache, &secrets(false)).unwrap();
        let mut c = base();
        c.listen.tcp = Some("0.0.0.0:7880".into());
        c.tls = Some(Tls {
            cert: "/c".into(),
            key: "/k".into(),
        });
        c.validate(Role::Cache, &secrets(true)).unwrap();
    }

    #[test]
    fn a_policy_needs_authentication_and_a_readable_file() {
        let dir = tempfile::tempdir().unwrap();
        let policy = dir.path().join("policy.toml");
        std::fs::write(&policy, "[[rule]]\nwho=[\"*\"]\nallow=[\"read\"]\n").unwrap();
        let mut c = base();
        c.auth.policy = Some(policy.clone());
        assert!(
            c.validate(Role::Cache, &secrets(false))
                .unwrap_err()
                .0
                .contains("anonymous")
        );
        c.validate(Role::Cache, &secrets(true)).unwrap();
        c.auth.policy = Some(dir.path().join("missing.toml"));
        assert!(c.validate(Role::Cache, &secrets(true)).is_err());
        std::fs::write(&policy, "garbage [").unwrap();
        c.auth.policy = Some(policy);
        assert!(c.validate(Role::Cache, &secrets(true)).is_err());
    }

    #[test]
    fn the_environment_overrides_and_secrets_are_not_printed() {
        let mut c = base();
        let env: HashMap<String, String> = [
            ("GRAFTWOOD_UPSTREAM".to_owned(), "10.0.0.1:1".to_owned()),
            ("GRAFTWOOD_UPSTREAM_TOKEN".to_owned(), "hunter2".to_owned()),
        ]
        .into();
        c.apply_env(&env);
        assert_eq!(c.upstream.address.as_deref(), Some("10.0.0.1:1"));
        let s = Secrets::from_env(&env);
        assert_eq!(s.upstream_token.as_deref(), Some("hunter2"));
        assert!(!format!("{s:?}").contains("hunter2"));
    }

    #[test]
    fn the_net_config_announces_the_tier() {
        assert!(
            base()
                .net_config(Role::Cache)
                .server_name
                .starts_with("graftwood-cache ")
        );
        assert!(
            base()
                .net_config(Role::Daemon)
                .server_name
                .starts_with("graftwood-daemon ")
        );
    }
}
