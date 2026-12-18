//! Starting, running and stopping a tier.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

use graftwood_client::config::ServerAddr;
use graftwood_client::pool::RetryPolicy;
use graftwood_net::{Authenticator, Handler, Listener, health, serve, tls};
use tokio::net::TcpListener;
use tokio::sync::watch;

use super::config::{Config, Secrets};
use crate::cache::CachingReader;
use crate::disk::DiskStore;
use crate::handler::ReadHandler;
use crate::metrics::{Metered, Prom};
use crate::role::Role;
use crate::store::MemoryStore;
use crate::upstream::{ClientUpstream, UpstreamConfig};
use crate::warm::{Recording, WarmConfig, Warmer};

fn usage_text(role: Role) -> String {
    let (name, above) = (role.name(), role.upstream().map_or("tier", Role::name));
    format!(
        "graftwood-{name}: the {name} tier, which serves immutable objects and asks the {above} only for what it lacks

USAGE:
    graftwood-{name} [--config FILE] [COMMAND]

COMMANDS:
    serve          Run the {name} (the default)
    health         Ask a running {name}'s health endpoint whether it is well
    check-config   Validate the configuration and exit

OPTIONS:
    --config FILE  The TOML configuration file (or set GRAFTWOOD_CONFIG)
    --help         Show this help
    --version      Show the version"
    )
}

enum Command {
    Serve,
    Health,
    CheckConfig,
}

fn usage_error(role: Role, message: &str) -> ExitCode {
    eprintln!("graftwood-{}: {message}\n\nTry --help.", role.name());
    ExitCode::from(2)
}

/// Exit codes: 0 success, 1 a runtime failure, 2 a usage or configuration error.
pub fn main(role: Role) -> ExitCode {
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
                println!("{}", usage_text(role));
                return ExitCode::SUCCESS;
            }
            "--version" | "-V" => {
                println!("graftwood-{} {}", role.name(), env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            "--config" => match args.next() {
                Some(path) => config_path = Some(path.into()),
                None => return usage_error(role, "--config needs a file"),
            },
            "serve" => command = Command::Serve,
            "health" => command = Command::Health,
            "check-config" => command = Command::CheckConfig,
            other => return usage_error(role, &format!("unexpected argument {other:?}")),
        }
    }
    let mut config = match &config_path {
        Some(path) => match Config::load(path) {
            Ok(c) => c,
            Err(e) => return usage_error(role, &e.to_string()),
        },
        None => Config::default(),
    };
    config.apply_env(&env);
    let secrets = Secrets::from_env(&env);

    match command {
        Command::CheckConfig => match config.validate(role, &secrets) {
            Ok(()) => {
                println!("configuration is valid");
                ExitCode::SUCCESS
            }
            Err(e) => usage_error(role, &e.to_string()),
        },
        Command::Health => {
            let Some(addr) = config
                .health
                .listen
                .as_deref()
                .and_then(|a| a.parse::<SocketAddr>().ok())
            else {
                return usage_error(role, "health.listen is not set to a host:port address");
            };
            match health::check(addr, Duration::from_secs(3)) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("graftwood-{}: {e}", role.name());
                    ExitCode::FAILURE
                }
            }
        }
        Command::Serve => {
            if let Err(e) = config.validate(role, &secrets) {
                return usage_error(role, &e.to_string());
            }
            init_logging(&config);
            match run(role, config, secrets) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    tracing::error!("{e}");
                    eprintln!("graftwood-{}: {e}", role.name());
                    ExitCode::FAILURE
                }
            }
        }
    }
}

fn init_logging(config: &Config) {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_new(&config.log.level).unwrap_or_else(|_| EnvFilter::new("info"));
    let builder = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr);
    let _ = if config.log.format == "json" {
        builder.json().try_init()
    } else {
        builder.try_init()
    };
}

fn run(role: Role, config: Config, secrets: Secrets) -> Result<(), String> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .max_blocking_threads(512)
        .build()
        .map_err(|e| format!("cannot start the runtime: {e}"))?;
    runtime.block_on(run_async(role, config, secrets))
}

/// The handler for a role, over its upstream.
fn build_handler(
    role: Role,
    config: &Config,
    secrets: &Secrets,
) -> Result<(Arc<dyn DynHandler>, Option<Warmer>), String> {
    let address = config.upstream.address.as_deref().expect("validated");
    let addr = ServerAddr::parse(address).map_err(|e| e.to_string())?;
    let ca_pem = match &config.upstream.ca {
        Some(path) => {
            Some(std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?)
        }
        None => None,
    };
    let upstream = ClientUpstream::connect(UpstreamConfig {
        role,
        addr,
        ca_pem,
        token: secrets.upstream_token.clone(),
        max_connections: config.upstream.max_connections,
        retry: RetryPolicy {
            attempts: config.upstream.attempts,
            first_pause: Duration::from_millis(50),
            longest_pause: Duration::from_secs(2),
        },
        timeout: Duration::from_secs(config.upstream.timeout_secs),
    })
    .map_err(|e| format!("the upstream {address} is not acceptable: {e}"))?;
    let policy = match &config.auth.policy {
        Some(path) => Some(Arc::new(
            graftwood_access::PolicyFile::open(path).map_err(|e| e.to_string())?,
        )),
        None => None,
    };
    fn policed<R: crate::ObjectReader>(
        handler: ReadHandler<R>,
        policy: &Option<Arc<graftwood_access::PolicyFile>>,
    ) -> ReadHandler<R> {
        match policy {
            Some(p) => handler.with_policy(Arc::clone(p)),
            None => handler,
        }
    }
    match role {
        Role::Cache => {
            let store = MemoryStore::new(
                usize::try_from(config.store.memory_mb.saturating_mul(1 << 20))
                    .unwrap_or(usize::MAX),
                Duration::from_secs(config.store.absent_ttl_secs),
            );
            Ok((
                Arc::new(policed(
                    ReadHandler::new(CachingReader::new(upstream, store)),
                    &policy,
                )),
                None,
            ))
        }
        Role::Daemon => {
            let dir = config.store.dir.as_deref().expect("validated");
            let store = DiskStore::open(
                dir,
                config.store.disk_mb.saturating_mul(1 << 20),
                usize::try_from(config.store.memory_mb.saturating_mul(1 << 20))
                    .unwrap_or(usize::MAX),
                Duration::from_secs(config.store.absent_ttl_secs),
            )
            .map_err(|e| format!("cannot open the object store in {}: {e}", dir.display()))?;
            let reader = Arc::new(Recording::new(
                CachingReader::with_limit(upstream, store, config.upstream.max_in_flight),
                config.warm.roots,
            ));
            let warmer = config.warm.enabled.then(|| {
                Warmer::start(
                    Arc::clone(&reader),
                    WarmConfig {
                        snapshot: config
                            .warm
                            .snapshot
                            .clone()
                            .unwrap_or_else(|| dir.join("snapshot")),
                        refresh: Duration::from_secs(config.warm.refresh_secs),
                        blob_budget: config.warm.blob_mb.saturating_mul(1 << 20),
                    },
                )
            });
            Ok((Arc::new(policed(ReadHandler::new(reader), &policy)), warmer))
        }
        Role::Server => Err("a server is not a tier".into()),
    }
}

/// A handler that can be shared as a trait object.
pub trait DynHandler: Send + Sync + 'static {
    fn handle_as(
        &self,
        who: &graftwood_net::Identity,
        request: graftwood_proto::wire::Request,
    ) -> graftwood_proto::wire::Reply;
    fn report(&self, out: &mut Prom);
}

impl<T: Handler + Metered> DynHandler for T {
    fn handle_as(
        &self,
        who: &graftwood_net::Identity,
        request: graftwood_proto::wire::Request,
    ) -> graftwood_proto::wire::Reply {
        Handler::handle_as(self, who, request)
    }

    fn report(&self, out: &mut Prom) {
        Metered::report(self, out);
    }
}

struct Dyn(Arc<dyn DynHandler>);

impl Handler for Dyn {
    fn handle(&self, request: graftwood_proto::wire::Request) -> graftwood_proto::wire::Reply {
        self.0
            .handle_as(&graftwood_net::Identity::anonymous(), request)
    }

    fn handle_as(
        &self,
        who: &graftwood_net::Identity,
        request: graftwood_proto::wire::Request,
    ) -> graftwood_proto::wire::Reply {
        self.0.handle_as(who, request)
    }
}

async fn run_async(role: Role, config: Config, secrets: Secrets) -> Result<(), String> {
    let (handler, mut warmer) = build_handler(role, &config, &secrets)?;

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
        tracing::info!(addr = %listener.local_addr().map(|a| a.to_string()).unwrap_or_default(), "listening on TCP");
        listeners.push(listener);
    }
    if let Some(path) = &config.listen.unix {
        let listener = Listener::unix(path)
            .map_err(|e| format!("cannot listen on {}: {e}", path.display()))?;
        tracing::info!(path = %path.display(), "listening on a unix socket");
        listeners.push(listener);
    }
    let auth: Arc<dyn Authenticator> =
        graftwood_net::authenticator(secrets.token.as_deref(), config.auth.tokens.as_deref())
            .map_err(|e| e.to_string())?;

    let net = config.net_config(role);
    let net_metrics = Arc::clone(&net.metrics);
    let (stop_tx, stop_rx) = watch::channel(false);
    let draining = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let health_task = match &config.health.listen {
        None => None,
        Some(addr) => {
            let listener = TcpListener::bind(addr.as_str())
                .await
                .map_err(|e| format!("cannot listen for health checks on {addr}: {e}"))?;
            tracing::info!(%addr, "health endpoint ready");
            // A tier that cannot reach the one above is still well: it serves
            // what it has.
            let drain_flag = Arc::clone(&draining);
            let probe: health::Probe = Arc::new(move || {
                if drain_flag.load(std::sync::atomic::Ordering::Relaxed) {
                    Err("draining".to_owned())
                } else {
                    Ok(())
                }
            });
            let metrics: health::Metrics = {
                let handler = Arc::clone(&handler);
                let warm_stats = warmer.as_ref().map(|w| Arc::clone(&w.stats));
                let tier = role.name();
                let net_metrics = Arc::clone(&net_metrics);
                Arc::new(move || {
                    let mut out = Prom::new(tier);
                    handler.report(&mut out);
                    if let Some(w) = &warm_stats {
                        use std::sync::atomic::Ordering::Relaxed;
                        out.counter(
                            "warm_rounds_total",
                            "Warm start rounds run.",
                            w.rounds.load(Relaxed),
                        );
                        out.counter("warm_trees_total", "Trees warmed.", w.trees.load(Relaxed));
                        out.counter("warm_blobs_total", "Blobs warmed.", w.blobs.load(Relaxed));
                        out.counter(
                            "warm_paused_rounds_total",
                            "Rounds paused by an outage above.",
                            w.interrupted_rounds.load(Relaxed),
                        );
                        out.counter(
                            "snapshots_written_total",
                            "Snapshots written.",
                            w.snapshots_written.load(Relaxed),
                        );
                    }
                    let mut text = out.finish();
                    text.push_str(&net_metrics.render(tier));
                    text
                })
            };
            Some(tokio::spawn(health::serve_with_metrics(
                listener,
                probe,
                Some(metrics),
                stop_rx,
            )))
        }
    };

    let shutdown = async {
        wait_for_signal().await;
        draining.store(true, std::sync::atomic::Ordering::Relaxed);
        let delay = config.limits.shutdown_delay_secs;
        if delay > 0 {
            tracing::info!(delay_secs = delay, "not ready; draining before closing");
            tokio::time::sleep(Duration::from_secs(delay)).await;
        }
        let _ = stop_tx.send(true);
    };
    let summary = serve(listeners, Arc::new(Dyn(handler)), net, auth, shutdown).await;
    if let Some(task) = health_task {
        let _ = task.await;
    }
    if let Some(mut warmer) = warmer.take() {
        // Writes the snapshot a last time.
        let _ = tokio::task::spawn_blocking(move || warmer.stop()).await;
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
