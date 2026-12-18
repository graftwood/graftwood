//! Client configuration and server addressing (task 5.11, ADR 0032).
//!
//! Settings come from, highest first: command-line overrides, environment
//! variables, the working copy's `.gw/config.toml`, the user's
//! `~/.config/graftwood/config.toml`, and built-in defaults. Files are TOML
//! and reject unknown keys, so a misspelt setting is noticed. A secret (the
//! access token) is never in a file: it comes from the environment or from a
//! file the config names, and is never printed.

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use graftwood_core::RepoId;
use serde::Deserialize;

use crate::tiers::Fallback;
use crate::{Client, ClientError, Options};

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

/// Where a server is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerAddr {
    /// `host:port`, plain.
    Tcp(String),
    /// `tls://host:port`, secured with TLS. The server's certificate must
    /// chain to the configured CA and be valid for the host name.
    Tls { addr: String, host: String },
    /// `unix:/path/to/socket`.
    Unix(PathBuf),
}

impl ServerAddr {
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let text = text.trim();
        if let Some(path) = text
            .strip_prefix("unix://")
            .or_else(|| text.strip_prefix("unix:"))
        {
            if path.is_empty() {
                return err("a unix server address needs a path: unix:/path/to/socket");
            }
            return Ok(Self::Unix(PathBuf::from(path)));
        }
        let (tls, rest) = match text.strip_prefix("tls://") {
            Some(rest) => (true, rest),
            None => (false, text.strip_prefix("tcp://").unwrap_or(text)),
        };
        let Some((host, port)) = rest.rsplit_once(':') else {
            return err(format!("server address {text:?} needs a port: host:port"));
        };
        if host.is_empty() || port.parse::<u16>().is_err() {
            return err(format!("server address {text:?} is not host:port"));
        }
        let host = host
            .trim_start_matches('[')
            .trim_end_matches(']')
            .to_owned();
        Ok(if tls {
            Self::Tls {
                addr: rest.to_owned(),
                host,
            }
        } else {
            Self::Tcp(rest.to_owned())
        })
    }
}

impl fmt::Display for ServerAddr {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Tcp(a) => write!(f, "{a}"),
            Self::Tls { addr, .. } => write!(f, "tls://{addr}"),
            Self::Unix(p) => write!(f, "unix:{}", p.display()),
        }
    }
}

/// One file's worth of settings. Every field is optional so layers merge.
#[derive(Clone, Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FileConfig {
    pub server: Option<String>,
    /// A daemon on this node, nearest of the tiers to read through. If unset,
    /// the default socket is used when it exists.
    pub daemon: Option<String>,
    /// A regional cache to read through, between the daemon and the server.
    pub cache_tier: Option<String>,
    pub repo: Option<String>,
    /// Who changesets are attributed to, as `Name <email>`.
    pub author: Option<String>,
    /// PEM file of certificate authorities to trust for `tls://` servers.
    pub ca: Option<PathBuf>,
    /// A file holding the access token.
    pub token_file: Option<PathBuf>,
    pub cache_dir: Option<PathBuf>,
    pub cache_max_mb: Option<u64>,
    /// Seconds to wait on a server before giving up.
    pub timeout_secs: Option<u64>,
}

impl FileConfig {
    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        toml::from_str(text).map_err(|e| ConfigError(e.to_string()))
    }

    pub fn load(path: &Path) -> Result<Option<Self>, ConfigError> {
        match std::fs::read_to_string(path) {
            Ok(text) => Self::parse(&text)
                .map(Some)
                .map_err(|e| ConfigError(format!("{}: {e}", path.display()))),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => err(format!("cannot read {}: {e}", path.display())),
        }
    }

    /// Fill each unset field from `lower`.
    fn or(self, lower: FileConfig) -> FileConfig {
        FileConfig {
            server: self.server.or(lower.server),
            daemon: self.daemon.or(lower.daemon),
            cache_tier: self.cache_tier.or(lower.cache_tier),
            repo: self.repo.or(lower.repo),
            author: self.author.or(lower.author),
            ca: self.ca.or(lower.ca),
            token_file: self.token_file.or(lower.token_file),
            cache_dir: self.cache_dir.or(lower.cache_dir),
            cache_max_mb: self.cache_max_mb.or(lower.cache_max_mb),
            timeout_secs: self.timeout_secs.or(lower.timeout_secs),
        }
    }
}

/// The settings in force, resolved.
#[derive(Clone)]
pub struct ClientConfig {
    pub server: Option<ServerAddr>,
    pub daemon: Option<ServerAddr>,
    pub cache_tier: Option<ServerAddr>,
    pub repo: Option<RepoId>,
    pub author: String,
    pub ca: Option<PathBuf>,
    pub token: Option<String>,
    pub cache_dir: PathBuf,
    pub cache_max_bytes: u64,
    pub timeout: Duration,
}

impl fmt::Debug for ClientConfig {
    /// Never prints the token.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ClientConfig")
            .field("server", &self.server)
            .field("daemon", &self.daemon)
            .field("cache_tier", &self.cache_tier)
            .field("repo", &self.repo)
            .field("author", &self.author)
            .field("token", &self.token.as_ref().map(|_| "<redacted>"))
            .field("cache_dir", &self.cache_dir)
            .field("cache_max_bytes", &self.cache_max_bytes)
            .finish_non_exhaustive()
    }
}

/// The user-level config path: `$GW_CONFIG`, else
/// `$XDG_CONFIG_HOME/graftwood/config.toml`, else
/// `~/.config/graftwood/config.toml`.
pub fn user_config_path(env: &HashMap<String, String>) -> Option<PathBuf> {
    if let Some(p) = env.get("GW_CONFIG").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(p));
    }
    let base = match env.get("XDG_CONFIG_HOME").filter(|v| !v.is_empty()) {
        Some(x) => PathBuf::from(x),
        None => PathBuf::from(env.get("HOME").filter(|v| !v.is_empty())?).join(".config"),
    };
    Some(base.join("graftwood").join("config.toml"))
}

/// The socket a daemon listens on by default, if one is there: in the user's
/// runtime directory, else the system-wide one.
fn discover_daemon(env: &HashMap<String, String>) -> Option<ServerAddr> {
    let mut candidates = Vec::new();
    if let Some(dir) = env.get("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        candidates.push(PathBuf::from(dir).join("graftwood").join("daemon.sock"));
    }
    candidates.push(PathBuf::from("/run/graftwood/daemon.sock"));
    candidates
        .into_iter()
        .find(|p| p.exists())
        .map(ServerAddr::Unix)
}

fn default_cache_dir(env: &HashMap<String, String>) -> PathBuf {
    if let Some(x) = env.get("XDG_CACHE_HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(x).join("graftwood");
    }
    match env.get("HOME").filter(|v| !v.is_empty()) {
        Some(home) => PathBuf::from(home).join(".cache").join("graftwood"),
        None => std::env::temp_dir().join("graftwood-cache"),
    }
}

impl ClientConfig {
    /// Resolve the configuration. `workspace` is the working copy's root, if
    /// there is one. `overrides` are settings from the command line.
    pub fn resolve(
        workspace: Option<&Path>,
        env: &HashMap<String, String>,
        overrides: FileConfig,
    ) -> Result<Self, ConfigError> {
        let get = |name: &str| env.get(name).filter(|v| !v.is_empty()).cloned();
        let from_env =
            FileConfig {
                server: get("GW_SERVER"),
                daemon: get("GW_DAEMON"),
                cache_tier: get("GW_CACHE_TIER"),
                repo: get("GW_REPO"),
                author: get("GW_AUTHOR"),
                ca: get("GW_CA").map(PathBuf::from),
                token_file: None,
                cache_dir: get("GW_CACHE_DIR").map(PathBuf::from),
                cache_max_mb: match get("GW_CACHE_MAX_MB") {
                    Some(v) => Some(v.parse().map_err(|_| {
                        ConfigError(format!("GW_CACHE_MAX_MB={v:?} is not a number"))
                    })?),
                    None => None,
                },
                timeout_secs: None,
            };
        let workspace_file = match workspace {
            Some(root) => FileConfig::load(&root.join(".gw").join("config.toml"))?,
            None => None,
        };
        let user_file = match user_config_path(env) {
            Some(path) => FileConfig::load(&path)?,
            None => None,
        };
        let merged = overrides
            .or(from_env)
            .or(workspace_file.unwrap_or_default())
            .or(user_file.unwrap_or_default());

        let server = merged
            .server
            .as_deref()
            .map(ServerAddr::parse)
            .transpose()?;
        let daemon = match merged.daemon.as_deref() {
            Some(text) => Some(
                ServerAddr::parse(text)
                    .map_err(|e| ConfigError(format!("daemon {text:?}: {}", e.0)))?,
            ),
            None => discover_daemon(env),
        };
        let cache_tier = merged
            .cache_tier
            .as_deref()
            .map(|text| {
                ServerAddr::parse(text)
                    .map_err(|e| ConfigError(format!("cache_tier {text:?}: {}", e.0)))
            })
            .transpose()?;
        let repo = match merged.repo.as_deref() {
            Some(name) => {
                Some(RepoId::new(name).map_err(|e| ConfigError(format!("repo {name:?}: {e}")))?)
            }
            None => None,
        };
        let token = match (get("GW_TOKEN"), &merged.token_file) {
            (Some(t), _) => Some(t),
            (None, Some(path)) => {
                let text = std::fs::read_to_string(path).map_err(|e| {
                    ConfigError(format!("cannot read token_file {}: {e}", path.display()))
                })?;
                Some(text.trim().to_owned()).filter(|t| !t.is_empty())
            }
            (None, None) => None,
        };
        let max_mb = merged.cache_max_mb.unwrap_or(1024);
        if max_mb == 0 {
            return err("cache_max_mb must be at least 1");
        }
        Ok(Self {
            server,
            daemon,
            cache_tier,
            repo,
            author: merged.author.unwrap_or_else(|| {
                get("USER")
                    .or_else(|| get("USERNAME"))
                    .unwrap_or_else(|| "unknown".into())
            }),
            ca: merged.ca,
            token,
            cache_dir: merged.cache_dir.unwrap_or_else(|| default_cache_dir(env)),
            cache_max_bytes: max_mb * 1024 * 1024,
            timeout: Duration::from_secs(merged.timeout_secs.unwrap_or(60).max(1)),
        })
    }

    pub fn require_server(&self) -> Result<&ServerAddr, ConfigError> {
        self.server.as_ref().ok_or_else(|| {
            ConfigError("no server is configured: set `server` in .gw/config.toml or the user config, GW_SERVER, or --server".into())
        })
    }

    pub fn require_repo(&self) -> Result<&RepoId, ConfigError> {
        self.repo.as_ref().ok_or_else(|| {
            ConfigError("no repository is configured: set `repo`, GW_REPO, or --repo".into())
        })
    }

    pub fn options(&self) -> Options {
        Options {
            client_name: format!("gw {}", env!("CARGO_PKG_VERSION")),
            credentials: self.token.clone().unwrap_or_default().into_bytes(),
            timeout: Some(self.timeout),
            max_version: None,
        }
    }

    /// Open a connection to the configured server.
    pub fn connect(&self) -> Result<Client, ClientError> {
        let addr = self
            .require_server()
            .map_err(|e| ClientError::Protocol(e.0))?;
        self.connect_to(addr)
    }

    /// Open a connection to any one address, with this configuration's
    /// credentials and trust.
    pub fn connect_to(&self, addr: &ServerAddr) -> Result<Client, ClientError> {
        let options = self.options();
        match addr {
            ServerAddr::Tcp(a) => Client::connect_tcp(a.as_str(), &options),
            ServerAddr::Unix(p) => Client::connect_unix(p, &options),
            ServerAddr::Tls { addr, host } => {
                let ca = self.ca.as_ref().ok_or_else(|| {
                    ClientError::Protocol(
                        "a tls:// server needs `ca`, a PEM file of trusted certificate authorities"
                            .into(),
                    )
                })?;
                let pem = std::fs::read(ca)?;
                Client::connect_tls(addr.as_str(), host, &pem, &options)
            }
        }
    }

    /// The places to read objects from, nearest first, the server last.
    pub fn read_tiers(&self) -> Result<Vec<(&'static str, ServerAddr)>, ConfigError> {
        let mut tiers = Vec::new();
        if let Some(a) = &self.daemon {
            tiers.push(("daemon", a.clone()));
        }
        if let Some(a) = &self.cache_tier {
            tiers.push(("cache", a.clone()));
        }
        tiers.push(("server", self.require_server()?.clone()));
        Ok(tiers)
    }

    /// Object reads that go through the daemon and cache if they are
    /// configured or found, and fall back outward to the server. Connections
    /// are made when first needed. Everything but immutable object reads must
    /// still use [`connect`](Self::connect): the server alone takes writes.
    pub fn reader(&self) -> Result<Fallback<Client>, ConfigError> {
        let tiers = self.read_tiers()?;
        let names = tiers.iter().map(|(n, _)| (*n).to_owned()).collect();
        let config = self.clone();
        Ok(Fallback::new(names, move |i| {
            config.connect_to(&tiers[i].1)
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn env(pairs: &[(&str, &str)]) -> HashMap<String, String> {
        pairs
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect()
    }

    #[test]
    fn server_addresses_in_every_form() {
        assert_eq!(
            ServerAddr::parse("localhost:7878").unwrap(),
            ServerAddr::Tcp("localhost:7878".into())
        );
        assert_eq!(
            ServerAddr::parse("tcp://10.0.0.1:1").unwrap(),
            ServerAddr::Tcp("10.0.0.1:1".into())
        );
        assert_eq!(
            ServerAddr::parse("tls://example.com:443").unwrap(),
            ServerAddr::Tls {
                addr: "example.com:443".into(),
                host: "example.com".into()
            }
        );
        assert_eq!(
            ServerAddr::parse("unix:/run/gw.sock").unwrap(),
            ServerAddr::Unix("/run/gw.sock".into())
        );
        assert_eq!(
            ServerAddr::parse("unix:///run/gw.sock").unwrap(),
            ServerAddr::Unix("/run/gw.sock".into())
        );
        for bad in [
            "",
            "nohost",
            "host:",
            ":80",
            "host:99999",
            "host:abc",
            "unix:",
            "tls://nope",
        ] {
            assert!(ServerAddr::parse(bad).is_err(), "{bad:?}");
        }
        for text in [
            "localhost:7878",
            "tls://example.com:443",
            "unix:/run/gw.sock",
        ] {
            assert_eq!(ServerAddr::parse(text).unwrap().to_string(), text);
        }
    }

    #[test]
    fn defaults_apply_with_nothing_configured() {
        let dir = tempfile::tempdir().unwrap();
        let cfg = ClientConfig::resolve(
            None,
            &env(&[("HOME", dir.path().to_str().unwrap()), ("USER", "ada")]),
            FileConfig::default(),
        )
        .unwrap();
        assert!(cfg.server.is_none() && cfg.repo.is_none());
        assert_eq!(cfg.author, "ada");
        assert_eq!(cfg.cache_dir, dir.path().join(".cache").join("graftwood"));
        assert_eq!(cfg.cache_max_bytes, 1024 * 1024 * 1024);
        assert!(cfg.require_server().is_err() && cfg.require_repo().is_err());
    }

    #[test]
    fn each_layer_overrides_the_ones_below_it() {
        let home = tempfile::tempdir().unwrap();
        let work = tempfile::tempdir().unwrap();
        let user_cfg = home.path().join(".config/graftwood");
        std::fs::create_dir_all(&user_cfg).unwrap();
        std::fs::write(
            user_cfg.join("config.toml"),
            "server = \"user:1\"\nrepo = \"from-user\"\nauthor = \"User <u@x>\"\ncache_max_mb = 10\n",
        )
        .unwrap();
        std::fs::create_dir_all(work.path().join(".gw")).unwrap();
        std::fs::write(
            work.path().join(".gw/config.toml"),
            "server = \"work:2\"\nrepo = \"from-work\"\n",
        )
        .unwrap();
        let base = env(&[("HOME", home.path().to_str().unwrap())]);

        let c = ClientConfig::resolve(Some(work.path()), &base, FileConfig::default()).unwrap();
        assert_eq!(
            c.server,
            Some(ServerAddr::Tcp("work:2".into())),
            "workspace beats user"
        );
        assert_eq!(c.repo.as_ref().unwrap().as_str(), "from-work");
        assert_eq!(
            c.author, "User <u@x>",
            "an unset field falls through to the user file"
        );
        assert_eq!(c.cache_max_bytes, 10 * 1024 * 1024);

        let mut with_env = base.clone();
        with_env.insert("GW_SERVER".into(), "env:3".into());
        let c = ClientConfig::resolve(Some(work.path()), &with_env, FileConfig::default()).unwrap();
        assert_eq!(
            c.server,
            Some(ServerAddr::Tcp("env:3".into())),
            "environment beats files"
        );

        let flags = FileConfig {
            server: Some("flag:4".into()),
            ..FileConfig::default()
        };
        let c = ClientConfig::resolve(Some(work.path()), &with_env, flags).unwrap();
        assert_eq!(
            c.server,
            Some(ServerAddr::Tcp("flag:4".into())),
            "flags beat everything"
        );
    }

    #[test]
    fn mistakes_are_reported_with_the_file_they_are_in() {
        let work = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(work.path().join(".gw")).unwrap();
        let file = work.path().join(".gw/config.toml");
        let e = env(&[]);
        for (text, needle) in [
            ("surprise = 1", "surprise"),
            ("server = \"nohost\"", "port"),
            ("repo = \"Not Valid\"", "repo"),
            ("token = \"secret\"", "token"),
            ("[[[", "TOML"),
        ] {
            std::fs::write(&file, text).unwrap();
            let msg = ClientConfig::resolve(Some(work.path()), &e, FileConfig::default())
                .unwrap_err()
                .0;
            assert!(
                msg.to_lowercase().contains(&needle.to_lowercase()) || msg.contains("config.toml"),
                "{text}: {msg}"
            );
        }
        std::fs::write(&file, "cache_max_mb = 0").unwrap();
        assert!(ClientConfig::resolve(Some(work.path()), &e, FileConfig::default()).is_err());
        assert!(
            ClientConfig::resolve(
                None,
                &env(&[("GW_CACHE_MAX_MB", "lots")]),
                FileConfig::default()
            )
            .is_err()
        );
    }

    #[test]
    fn the_token_comes_from_the_environment_or_a_file_and_is_never_printed() {
        let dir = tempfile::tempdir().unwrap();
        let token_file = dir.path().join("token");
        std::fs::write(&token_file, "from-file\n").unwrap();
        let flags = FileConfig {
            token_file: Some(token_file.clone()),
            ..FileConfig::default()
        };
        let c = ClientConfig::resolve(None, &env(&[]), flags.clone()).unwrap();
        assert_eq!(c.token.as_deref(), Some("from-file"));
        let c = ClientConfig::resolve(None, &env(&[("GW_TOKEN", "from-env")]), flags).unwrap();
        assert_eq!(c.token.as_deref(), Some("from-env"), "the environment wins");
        assert!(!format!("{c:?}").contains("from-env"));
        let missing = FileConfig {
            token_file: Some(dir.path().join("nope")),
            ..FileConfig::default()
        };
        assert!(ClientConfig::resolve(None, &env(&[]), missing).is_err());
    }

    #[test]
    fn the_user_config_location_follows_the_environment() {
        assert_eq!(
            user_config_path(&env(&[("GW_CONFIG", "/x/y.toml")])),
            Some("/x/y.toml".into())
        );
        assert_eq!(
            user_config_path(&env(&[("XDG_CONFIG_HOME", "/xdg"), ("HOME", "/h")])),
            Some("/xdg/graftwood/config.toml".into())
        );
        assert_eq!(
            user_config_path(&env(&[("HOME", "/h")])),
            Some("/h/.config/graftwood/config.toml".into())
        );
        assert_eq!(user_config_path(&env(&[])), None);
    }

    #[test]
    fn tiers_are_read_from_settings_nearest_first_with_the_server_last() {
        let c = ClientConfig::resolve(
            None,
            &env(&[
                ("GW_SERVER", "server.example:7878"),
                ("GW_CACHE_TIER", "cache.example:7879"),
                ("GW_DAEMON", "unix:/run/gw.sock"),
            ]),
            FileConfig::default(),
        )
        .unwrap();
        let tiers = c.read_tiers().unwrap();
        let names: Vec<&str> = tiers.iter().map(|(n, _)| *n).collect();
        assert_eq!(names, ["daemon", "cache", "server"]);
        assert_eq!(tiers[0].1, ServerAddr::Unix("/run/gw.sock".into()));
        // With neither, only the server.
        let c = ClientConfig::resolve(
            None,
            &env(&[("GW_SERVER", "server.example:7878")]),
            FileConfig::default(),
        )
        .unwrap();
        assert_eq!(c.read_tiers().unwrap().len(), 1);
        // The tiers need a server to fall back to.
        let c = ClientConfig::resolve(
            None,
            &env(&[("GW_DAEMON", "unix:/run/gw.sock")]),
            FileConfig::default(),
        )
        .unwrap();
        assert!(c.read_tiers().is_err());
    }

    #[test]
    fn a_daemon_socket_is_discovered_only_if_it_exists() {
        let dir = tempfile::tempdir().unwrap();
        let socket_dir = dir.path().join("graftwood");
        let vars = env(&[("XDG_RUNTIME_DIR", dir.path().to_str().unwrap())]);
        let none = ClientConfig::resolve(None, &vars, FileConfig::default()).unwrap();
        assert_eq!(none.daemon, None);
        std::fs::create_dir_all(&socket_dir).unwrap();
        std::fs::write(socket_dir.join("daemon.sock"), b"").unwrap();
        let found = ClientConfig::resolve(None, &vars, FileConfig::default()).unwrap();
        assert_eq!(
            found.daemon,
            Some(ServerAddr::Unix(socket_dir.join("daemon.sock")))
        );
        // Explicit settings win over discovery.
        let mut vars = vars;
        vars.insert("GW_DAEMON".into(), "127.0.0.1:9".into());
        let set = ClientConfig::resolve(None, &vars, FileConfig::default()).unwrap();
        assert_eq!(set.daemon, Some(ServerAddr::Tcp("127.0.0.1:9".into())));
    }

    #[test]
    fn a_bad_tier_address_names_the_setting() {
        for (name, setting) in [("GW_DAEMON", "daemon"), ("GW_CACHE_TIER", "cache_tier")] {
            let e = ClientConfig::resolve(None, &env(&[(name, "tls://")]), FileConfig::default())
                .unwrap_err();
            assert!(e.0.contains(setting), "{e}");
        }
    }
}
