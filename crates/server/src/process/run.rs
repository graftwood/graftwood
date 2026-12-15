//! Starting, running and stopping the server process.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use graftwood_core::RepoId;
use graftwood_store::{BlobStore, FsBlobStore, S3BlobStore, SqliteStore};
use tokio::net::TcpListener;
use tokio::sync::watch;

use super::config::{Blobs, Config, Secrets};
use super::health;
use crate::Server;
use crate::net::{AllowAll, Authenticator, Listener, StaticToken, serve, tls};

const USAGE: &str = "\
graftwood-server: the graftwood server

USAGE:
    graftwood-server [--config FILE] [COMMAND]

COMMANDS:
    serve          Run the server (the default)
    health         Ask a running server's health endpoint whether it is well,
                   and exit 0 if it is. Uses health.listen from the config.
    check-config   Validate the configuration and exit

OPTIONS:
    --config FILE  The TOML configuration file (or set GRAFTWOOD_CONFIG)
    --help         Show this help
    --version      Show the version

Settings and secrets can come from the environment: see docs/server.md.";

enum Command {
    Serve,
    Health,
    CheckConfig,
}

/// Exit codes: 0 success, 1 a runtime failure, 2 a usage or configuration
/// error.
pub fn main() -> ExitCode {
    let env: HashMap<String, String> = std::env::vars().collect();
    let mut args = std::env::args().skip(1);
    let mut command = Command::Serve;
    let mut config_path: Option<PathBuf> = env
        .get("GRAFTWOOD_CONFIG")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--help" | "-h" => {
                println!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "--version" | "-V" => {
                println!("graftwood-server {}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--config" => match args.next() {
                Some(path) => config_path = Some(path.into()),
                None => return usage_error("--config needs a file"),
            },
            "serve" => command = Command::Serve,
            "health" => command = Command::Health,
            "check-config" => command = Command::CheckConfig,
            other => return usage_error(&format!("unexpected argument {other:?}")),
        }
    }

    let mut config = match &config_path {
        Some(path) => match Config::load(path) {
            Ok(config) => config,
            Err(e) => return usage_error(&e.to_string()),
        },
        None => Config::default(),
    };
    config.apply_env(&env);
    let secrets = Secrets::from_env(&env);

    match command {
        Command::CheckConfig => match config.validate(&secrets) {
            Ok(()) => {
                println!("configuration is valid");
                ExitCode::SUCCESS
            }
            Err(e) => usage_error(&e.to_string()),
        },
        Command::Health => {
            let Some(addr) = config
                .health
                .listen
                .as_deref()
                .and_then(|a| a.parse::<SocketAddr>().ok())
            else {
                return usage_error("health.listen is not set to a host:port address");
            };
            match health::check(addr, Duration::from_secs(3)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("graftwood-server: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Serve => {
            if let Err(e) = config.validate(&secrets) {
                return usage_error(&e.to_string());
            }
            init_logging(&config);
            match run(config, secrets) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    tracing::error!("{e}");
                    eprintln!("graftwood-server: {e}");
                    ExitCode::FAILURE
                }
            }
        }
    }
}

fn usage_error(message: &str) -> ExitCode {
    eprintln!("graftwood-server: {message}\n\nTry --help.");
    ExitCode::from(2)
}

fn init_logging(config: &Config) {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_new(&config.log.level).unwrap_or_else(|_| EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr);
    // Logs go to stderr so stdout stays free for output. A second
    // initialisation (in tests that call `run` twice) is ignored.
    let _ = if config.log.format == "json" {
        builder.json().try_init()
    } else {
        builder.try_init()
    };
}

type Store = Server<Arc<dyn BlobStore>, Arc<SqliteStore>>;

fn open_stores(config: &Config, secrets: &Secrets) -> Result<Store, String> {
    let db = config.storage.database.as_ref().expect("validated");
    if let Some(parent) = db.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent)
            .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
    }
    let meta = Arc::new(
        SqliteStore::open(db)
            .map_err(|e| format!("cannot open the database {}: {e}", db.display()))?,
    );
    let blobs: Arc<dyn BlobStore> = match config.storage.blobs.as_ref().expect("validated") {
        Blobs::Fs { path } => Arc::new(
            FsBlobStore::open(path)
                .map_err(|e| format!("cannot open the blob directory {}: {e}", path.display()))?,
        ),
        Blobs::S3 { .. } => {
            let s3 = config.s3_config(secrets).expect("validated");
            Arc::new(S3BlobStore::new(s3).map_err(|e| format!("cannot set up S3 storage: {e}"))?)
        }
    };
    Ok(Server::new(blobs, meta).with_limits(config.server_limits()))
}

fn run(config: Config, secrets: Secrets) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .max_blocking_threads(config.limits.max_blocking_threads)
        .build()
        .map_err(|e| format!("cannot start the runtime: {e}"))?;
    runtime.block_on(run_async(config, secrets))
}

async fn run_async(config: Config, secrets: Secrets) -> Result<(), String> {
    let server = Arc::new(open_stores(&config, &secrets)?);

    let mut listeners = Vec::new();
    if let Some(addr) = &config.listen.tcp {
        let mut listener = Listener::tcp(addr.as_str())
            .await
            .map_err(|e| format!("cannot listen on {addr}: {e}"))?;
        if let Some(t) = &config.tls {
            let acceptor = tls::acceptor_from_pem(&t.cert, &t.key)
                .map_err(|e| format!("TLS setup failed: {e}"))?;
            listener = listener.with_tls(acceptor);
        }
        tracing::info!(addr = %listener.local_addr().map(|a| a.to_string()).unwrap_or_default(), tls = config.tls.is_some(), "listening on TCP");
        listeners.push(listener);
    }
    if let Some(path) = &config.listen.unix {
        let listener = Listener::unix(path)
            .map_err(|e| format!("cannot listen on {}: {e}", path.display()))?;
        tracing::info!(path = %path.display(), "listening on a unix socket");
        listeners.push(listener);
    }

    let auth: Arc<dyn Authenticator> = match &secrets.token {
        Some(token) => Arc::new(StaticToken::new(token.as_bytes())),
        None => {
            if config.listen.tcp.is_some() {
                tracing::warn!(
                    "no GRAFTWOOD_TOKEN is set: every client that can connect is let in"
                );
            }
            Arc::new(AllowAll)
        }
    };

    let (stop_tx, stop_rx) = watch::channel(false);
    let health_task = match &config.health.listen {
        None => None,
        Some(addr) => {
            let listener = TcpListener::bind(addr.as_str())
                .await
                .map_err(|e| format!("cannot listen for health checks on {addr}: {e}"))?;
            tracing::info!(%addr, "health endpoint ready");
            let probe_server = Arc::clone(&server);
            let probe: health::Probe = Arc::new(move || {
                let repo = RepoId::new("health-probe").expect("a valid name");
                probe_server
                    .list_refs(&repo)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            });
            Some(tokio::spawn(health::serve(listener, probe, stop_rx)))
        }
    };

    let shutdown = async {
        wait_for_signal().await;
        // Tell the health endpoint first, so orchestrators stop sending work.
        let _ = stop_tx.send(true);
    };
    let summary = serve(listeners, server, config.net_config(), auth, shutdown).await;
    if let Some(task) = health_task {
        let _ = task.await;
    }
    tracing::info!(
        accepted = summary.accepted,
        rejected = summary.rejected,
        drained = summary.drained,
        "stopped"
    );
    Ok(())
}

async fn wait_for_signal() {
    use tokio::signal::unix::{SignalKind, signal};
    let mut term = signal(SignalKind::terminate()).expect("a SIGTERM handler");
    let mut int = signal(SignalKind::interrupt()).expect("a SIGINT handler");
    tokio::select! {
        _ = term.recv() => tracing::info!("received SIGTERM"),
        _ = int.recv() => tracing::info!("received SIGINT"),
    }
}
