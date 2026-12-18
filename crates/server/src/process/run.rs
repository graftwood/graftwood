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
use crate::Server;
use crate::derive::{KINDS, Maintenance};
use crate::net::{Authenticator, Listener, serve, tls};
use graftwood_net::health;

const USAGE: &str = "\
graftwood-server: the graftwood server

USAGE:
    graftwood-server [--config FILE] [COMMAND]

COMMANDS:
    serve          Run the server (the default)
    health         Ask a running server's health endpoint whether it is well,
                   and exit 0 if it is. Uses health.listen from the config.
    check-config   Validate the configuration and exit
    token new NAME --kind KIND [--days N] [--file FILE]
                   Issue an access token and add its (hashed) line to the token
                   file (auth.tokens, or --file). KIND is person, job, agent or
                   service (a cache or daemon). The token is printed once and
                   is not kept anywhere else. Revoke one by deleting its line.
    permissions reindex REPO
                   Record where every tree and blob of REPO has been put, so
                   the permission policy can check reads by ID. Needed once for
                   data written before permissions existed. Safe to repeat.
    gc REPO [--dry-run] [--unlanded-days N] [--grace-hours N]
                   Remove what nothing refers to: changesets that were never
                   landed (after gc.unlanded_retention_days, 14), and blobs,
                   trees and derived data nothing uses (after gc.grace_hours,
                   24). Landed history is never removed. Safe while serving.
                   --dry-run reports what would go and removes nothing.
    backup DEST [--metadata-only]
                   Copy a consistent snapshot of the database and every blob
                   file into the directory DEST, without stopping the server.
                   Repeating it into the same DEST copies only new blobs. With
                   S3 blob storage, back the bucket up with the provider's
                   tools and use --metadata-only here.
    restore SRC [--force] [--quick]
                   Put the backup in SRC where the configured database and blob
                   directory go, then check every repository (fsck, reading
                   every blob unless --quick). Refuses if the database or blob
                   directory exist; --force moves them aside instead. Run it
                   with the server stopped.
    fsck REPO [--blobs] [--recompute]
                   Check REPO's integrity: every changeset, tree and blob
                   hashes to its ID, parents and refs exist, ancestry agrees,
                   and every tree and blob in use is present. --blobs reads
                   every blob; --recompute rebuilds every root tree from the
                   changes and compares. Exits 1 if anything is wrong.
    derive WHAT KIND REPO [--batch N]
                   Maintain derived data directly in the stores, with the
                   server stopped or running. WHAT is backfill (compute what
                   is missing), verify (check stored values, exit 1 if any is
                   missing or wrong) or recompute (replace everything). KIND
                   is one of skip-list, path-index, blame, copies.

OPTIONS:
    --config FILE  The TOML configuration file (or set GRAFTWOOD_CONFIG)
    --help         Show this help
    --version      Show the version

Settings and secrets can come from the environment: see docs/server.md.";

enum Command {
    Reindex {
        repo: String,
    },
    Token {
        name: String,
        kind: String,
        days: Option<u64>,
        file: Option<PathBuf>,
    },
    Serve,
    Health,
    CheckConfig,
    Gc {
        repo: String,
        dry_run: bool,
        unlanded_days: Option<u64>,
        grace_hours: Option<u64>,
    },
    Backup {
        dest: PathBuf,
        metadata_only: bool,
    },
    Restore {
        src: PathBuf,
        force: bool,
        quick: bool,
    },
    Fsck {
        repo: String,
        blobs: bool,
        recompute: bool,
    },
    Derive {
        what: Maintenance,
        kind: String,
        repo: String,
        batch: usize,
    },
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
            "permissions" => match (args.next().as_deref(), args.next()) {
                (Some("reindex"), Some(repo)) => command = Command::Reindex { repo },
                _ => return usage_error("permissions needs `reindex REPO`"),
            },
            "token" => {
                let (Some(sub), Some(name)) = (args.next(), args.next()) else {
                    return usage_error("token needs `new NAME --kind KIND`");
                };
                if sub != "new" {
                    return usage_error(&format!("unknown token action {sub:?}"));
                }
                let (mut kind, mut days, mut file) = (None, None, None);
                while let Some(flag) = args.next() {
                    match (flag.as_str(), args.next()) {
                        ("--kind", Some(v)) => kind = Some(v),
                        ("--days", Some(v)) => match v.parse::<u64>() {
                            Ok(n) if n > 0 => days = Some(n),
                            _ => return usage_error("--days needs a positive number"),
                        },
                        ("--file", Some(v)) => file = Some(PathBuf::from(v)),
                        (other, _) => {
                            return usage_error(&format!("unexpected token argument {other:?}"));
                        }
                    }
                }
                let Some(kind) = kind else {
                    return usage_error("token new needs --kind person, job, agent or service");
                };
                command = Command::Token {
                    name,
                    kind,
                    days,
                    file,
                };
            }
            "backup" => {
                let Some(dest) = args.next() else {
                    return usage_error("backup needs a destination directory");
                };
                let mut metadata_only = false;
                for flag in args.by_ref() {
                    match flag.as_str() {
                        "--metadata-only" => metadata_only = true,
                        other => {
                            return usage_error(&format!("unexpected backup argument {other:?}"));
                        }
                    }
                }
                command = Command::Backup {
                    dest: dest.into(),
                    metadata_only,
                };
            }
            "restore" => {
                let Some(src) = args.next() else {
                    return usage_error("restore needs the backup directory");
                };
                let (mut force, mut quick) = (false, false);
                for flag in args.by_ref() {
                    match flag.as_str() {
                        "--force" => force = true,
                        "--quick" => quick = true,
                        other => {
                            return usage_error(&format!("unexpected restore argument {other:?}"));
                        }
                    }
                }
                command = Command::Restore {
                    src: src.into(),
                    force,
                    quick,
                };
            }
            "fsck" => {
                let Some(repo) = args.next() else {
                    return usage_error("fsck needs REPO");
                };
                let (mut blobs, mut recompute) = (false, false);
                for flag in args.by_ref() {
                    match flag.as_str() {
                        "--blobs" => blobs = true,
                        "--recompute" => recompute = true,
                        other => {
                            return usage_error(&format!("unexpected fsck argument {other:?}"));
                        }
                    }
                }
                command = Command::Fsck {
                    repo,
                    blobs,
                    recompute,
                };
            }
            "gc" => {
                let Some(repo) = args.next() else {
                    return usage_error("gc needs REPO");
                };
                let (mut dry_run, mut unlanded_days, mut grace_hours) = (false, None, None);
                while let Some(flag) = args.next() {
                    match flag.as_str() {
                        "--dry-run" => dry_run = true,
                        "--unlanded-days" | "--grace-hours" => {
                            let Some(n) = args.next().and_then(|v| v.parse::<u64>().ok()) else {
                                return usage_error(&format!("{flag} needs a number"));
                            };
                            if flag == "--grace-hours" {
                                grace_hours = Some(n);
                            } else {
                                unlanded_days = Some(n);
                            }
                        }
                        other => return usage_error(&format!("unexpected gc argument {other:?}")),
                    }
                }
                command = Command::Gc {
                    repo,
                    dry_run,
                    unlanded_days,
                    grace_hours,
                };
            }
            "derive" => {
                let (Some(what), Some(kind), Some(repo)) = (args.next(), args.next(), args.next())
                else {
                    return usage_error("derive needs WHAT, KIND and REPO");
                };
                let what = match what.as_str() {
                    "backfill" => Maintenance::Backfill,
                    "verify" => Maintenance::Verify,
                    "recompute" => Maintenance::Recompute,
                    other => return usage_error(&format!("unknown derive action {other:?}")),
                };
                if !KINDS.contains(&kind.as_str()) {
                    return usage_error(&format!(
                        "unknown derived-data kind {kind:?}; the kinds are {}",
                        KINDS.join(", ")
                    ));
                }
                command = Command::Derive {
                    what,
                    kind,
                    repo,
                    batch: 1000,
                };
            }
            "--batch" => match (
                args.next().and_then(|n| n.parse::<usize>().ok()),
                &mut command,
            ) {
                (Some(n), Command::Derive { batch, .. }) if n > 0 => *batch = n,
                _ => {
                    return usage_error(
                        "--batch needs a positive number, after the derive command",
                    );
                }
            },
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
        Command::Reindex { repo } => {
            let Ok(repo) = RepoId::new(&repo) else {
                return usage_error(&format!("{repo:?} is not a valid repository name"));
            };
            if let Err(e) = config.validate(&secrets) {
                return usage_error(&e.to_string());
            }
            let server = match open_stores(&config, &secrets) {
                Ok(server) => server,
                Err(e) => {
                    eprintln!("graftwood-server: {e}");
                    return ExitCode::FAILURE;
                }
            };
            match server.reindex_placements(&repo) {
                Ok(n) => {
                    println!("{repo}: {n} changesets indexed");
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("graftwood-server: indexing stopped: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Backup {
            dest,
            metadata_only,
        } => {
            if let Err(e) = config.validate(&secrets) {
                return usage_error(&e.to_string());
            }
            let db = config.storage.database.clone().expect("validated");
            let blobs = match config.storage.blobs.as_ref().expect("validated") {
                Blobs::Fs { path } if !metadata_only => Some(path.clone()),
                Blobs::Fs { .. } => None,
                Blobs::S3 { .. } if metadata_only => None,
                Blobs::S3 { .. } => {
                    return usage_error(
                        "the blobs are in S3, which this cannot copy: back the bucket up with your provider's tools and pass --metadata-only",
                    );
                }
            };
            match crate::backup::backup(&db, blobs.as_deref(), &dest) {
                Ok(r) => {
                    println!(
                        "backup written to {}: database schema {}, {} blobs copied ({} bytes), {} already there{}",
                        dest.display(),
                        r.schema_version,
                        r.blobs_copied,
                        r.blob_bytes_copied,
                        r.blobs_unchanged,
                        if r.metadata_only {
                            ", metadata only"
                        } else {
                            ""
                        },
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("graftwood-server: backup failed: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Restore { src, force, quick } => {
            if let Err(e) = config.validate(&secrets) {
                return usage_error(&e.to_string());
            }
            let db = config.storage.database.clone().expect("validated");
            let blobs = match config.storage.blobs.as_ref().expect("validated") {
                Blobs::Fs { path } => Some(path.clone()),
                Blobs::S3 { .. } => None,
            };
            let report = match crate::backup::restore(&src, &db, blobs.as_deref(), force) {
                Ok(r) => r,
                Err(e) => {
                    eprintln!("graftwood-server: restore failed: {e}");
                    return ExitCode::FAILURE;
                }
            };
            for aside in &report.moved_aside {
                println!("moved aside: {}", aside.display());
            }
            println!(
                "restored database schema {} and {} blobs; repositories: {}",
                report.schema_version,
                report.blobs_copied,
                report
                    .repos
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            let server = match open_stores(&config, &secrets) {
                Ok(server) => server,
                Err(e) => {
                    eprintln!("graftwood-server: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let opts = crate::fsck::FsckOptions {
                verify_blobs: !quick,
                recompute: false,
                ..crate::fsck::FsckOptions::default()
            };
            let mut clean = true;
            for repo in &report.repos {
                match server.check_integrity(repo, &opts) {
                    Ok(r) => {
                        for problem in &r.problems {
                            println!("{repo}: PROBLEM {problem}");
                        }
                        println!(
                            "{repo}: checked {} changesets, {} trees, {} blobs: {}",
                            r.changesets,
                            r.trees,
                            r.blobs,
                            if r.is_clean() { "clean" } else { "DAMAGED" }
                        );
                        clean &= r.is_clean();
                    }
                    Err(e) => {
                        eprintln!("graftwood-server: {repo}: the check could not finish: {e}");
                        clean = false;
                    }
                }
            }
            if clean {
                println!("restore complete and verified");
                ExitCode::SUCCESS
            } else {
                eprintln!(
                    "graftwood-server: the restored data has problems: do not start the server on it"
                );
                ExitCode::FAILURE
            }
        }
        Command::Fsck {
            repo,
            blobs,
            recompute,
        } => {
            let Ok(repo) = RepoId::new(&repo) else {
                return usage_error(&format!("{repo:?} is not a valid repository name"));
            };
            if let Err(e) = config.validate(&secrets) {
                return usage_error(&e.to_string());
            }
            let server = match open_stores(&config, &secrets) {
                Ok(server) => server,
                Err(e) => {
                    eprintln!("graftwood-server: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let opts = crate::fsck::FsckOptions {
                verify_blobs: blobs,
                recompute,
                ..crate::fsck::FsckOptions::default()
            };
            match server.check_integrity(&repo, &opts) {
                Ok(r) => {
                    for problem in &r.problems {
                        println!("{repo}: PROBLEM {problem}");
                    }
                    if r.problem_count > r.problems.len() as u64 {
                        println!(
                            "{repo}: ... and {} more",
                            r.problem_count - r.problems.len() as u64
                        );
                    }
                    println!(
                        "{repo}: checked {} changesets, {} trees, {} blobs ({} read): {}",
                        r.changesets,
                        r.trees,
                        r.blobs,
                        r.blobs_verified,
                        if r.is_clean() {
                            "clean".to_owned()
                        } else {
                            format!("{} problems", r.problem_count)
                        }
                    );
                    if r.is_clean() {
                        ExitCode::SUCCESS
                    } else {
                        ExitCode::FAILURE
                    }
                }
                Err(e) => {
                    eprintln!("graftwood-server: the check could not finish: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::Gc {
            repo,
            dry_run,
            unlanded_days,
            grace_hours,
        } => {
            let Ok(repo) = RepoId::new(&repo) else {
                return usage_error(&format!("{repo:?} is not a valid repository name"));
            };
            if let Err(e) = config.validate(&secrets) {
                return usage_error(&e.to_string());
            }
            let server = match open_stores(&config, &secrets) {
                Ok(server) => server,
                Err(e) => {
                    eprintln!("graftwood-server: {e}");
                    return ExitCode::FAILURE;
                }
            };
            let opts = crate::gc::GcOptions {
                unlanded_retention: Duration::from_secs(
                    unlanded_days.unwrap_or(config.gc.unlanded_retention_days) * 86_400,
                ),
                grace: Duration::from_secs(grace_hours.unwrap_or(config.gc.grace_hours) * 3_600),
                dry_run,
                max_marked: config.gc.max_marked,
                ..crate::gc::GcOptions::default()
            };
            match server.collect_garbage(&repo, &opts) {
                Ok(r) => {
                    let verb = if r.dry_run { "would remove" } else { "removed" };
                    println!(
                        "{repo}: {verb} {} unlanded changesets ({} kept), {} trees ({} live), {} blobs ({} live), {} bytes of blobs",
                        r.changesets_removed,
                        r.changesets_kept,
                        r.trees_removed,
                        r.trees_live,
                        r.blobs_removed,
                        r.blobs_live,
                        r.blob_bytes_freed,
                    );
                    if r.blobs_skipped {
                        println!(
                            "{repo}: this blob store cannot list or delete blobs, so none were removed: use the bucket's own lifecycle rules"
                        );
                    }
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!(
                        "graftwood-server: collection stopped, nothing further was removed: {e}"
                    );
                    ExitCode::FAILURE
                }
            }
        }
        Command::Token {
            name,
            kind,
            days,
            file,
        } => {
            let kind = match kind.as_str() {
                "person" => crate::net::Kind::Person,
                "job" => crate::net::Kind::Job,
                "agent" => crate::net::Kind::Agent,
                "service" => crate::net::Kind::Service,
                other => {
                    return usage_error(&format!(
                        "unknown kind {other:?}: use person, job, agent or service"
                    ));
                }
            };
            let Some(path) = file.or_else(|| config.auth.tokens.clone()) else {
                return usage_error(
                    "no token file: set auth.tokens in the configuration or pass --file",
                );
            };
            let expires = days.map(|d| crate::net::unix_now() + d * 86_400);
            match crate::net::issue_to_file(&path, &name, kind, expires) {
                Ok(token) => {
                    println!("{token}");
                    eprintln!(
                        "added {} {name} to {}. This token is shown only now.",
                        kind.as_str(),
                        path.display()
                    );
                    ExitCode::SUCCESS
                }
                Err(e) => {
                    eprintln!("graftwood-server: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Command::CheckConfig => match config.validate(&secrets) {
            Ok(()) => {
                println!("configuration is valid");
                ExitCode::SUCCESS
            }
            Err(e) => usage_error(&e.to_string()),
        },
        Command::Derive {
            what,
            kind,
            repo,
            batch,
        } => {
            if let Err(e) = config.validate_storage(&secrets) {
                return usage_error(&e.to_string());
            }
            init_logging(&config);
            derive(&config, &secrets, what, &kind, &repo, batch)
        }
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
    let mut server = Server::new(blobs, meta).with_limits(config.server_limits());
    if !config.gate.is_empty() {
        let gates = config
            .gate
            .iter()
            .map(|g| crate::gate::HttpGate {
                refs: g.refs.clone(),
                url: g.url.clone(),
                secret: g
                    .secret_env
                    .as_deref()
                    .and_then(|var| secrets.named(var))
                    .map(|s| s.as_bytes().to_vec()),
                fail_open: g.fail_open,
            })
            .collect();
        let timeout = config
            .gate
            .iter()
            .filter_map(|g| g.timeout_secs)
            .max()
            .map_or(Duration::from_secs(10), Duration::from_secs);
        server = server.with_ref_gate(Arc::new(crate::gate::Gates::http(gates, timeout)));
    }
    for kind in &config.derived.eager {
        server = match kind.as_str() {
            "skip-list" => server.with_eager::<crate::skiplist::Skips>(),
            "path-index" => server.with_eager::<crate::path_history::PathIndex>(),
            "blame" => server.with_eager::<crate::blame::Blame>(),
            "copies" => server.with_eager::<crate::copies::Copies>(),
            other => return Err(format!("unknown derived kind {other:?}")),
        };
    }
    Ok(server)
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

    let auth: Arc<dyn Authenticator> =
        crate::net::authenticator(secrets.token.as_deref(), config.auth.tokens.as_deref())
            .map_err(|e| e.to_string())?;
    if secrets.token.is_none() && config.auth.tokens.is_none() && config.listen.tcp.is_some() {
        tracing::warn!(
            "no GRAFTWOOD_TOKEN or auth.tokens is set: every client that can connect is let in"
        );
    }

    let net = config.net_config();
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
            let probe_server = Arc::clone(&server);
            let drain_flag = Arc::clone(&draining);
            let probe: health::Probe = Arc::new(move || {
                if drain_flag.load(std::sync::atomic::Ordering::Relaxed) {
                    return Err("draining".to_owned());
                }
                let repo = RepoId::new("health-probe").expect("a valid name");
                probe_server
                    .list_refs(&repo)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            });
            let metrics: health::Metrics = {
                let net_metrics = Arc::clone(&net_metrics);
                Arc::new(move || {
                    format!(
                        "# TYPE graftwood_build_info gauge\ngraftwood_build_info{{tier=\"server\",version=\"{}\"}} 1\n{}",
                        env!("CARGO_PKG_VERSION"),
                        net_metrics.render("server")
                    )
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
        // Say "not ready" first and keep serving for a while, so orchestrators
        // stop sending work before the listeners close.
        draining.store(true, std::sync::atomic::Ordering::Relaxed);
        let delay = config.limits.shutdown_delay_secs;
        if delay > 0 {
            tracing::info!(delay_secs = delay, "not ready; draining before closing");
            tokio::time::sleep(Duration::from_secs(delay)).await;
        }
        let _ = stop_tx.send(true);
    };
    let hooks = start_webhooks(&config, &secrets, &server)?;
    let summary = match &config.auth.policy {
        Some(path) => {
            let policy =
                Arc::new(graftwood_access::PolicyFile::open(path).map_err(|e| e.to_string())?);
            tracing::info!(policy = %path.display(), "permissions are enforced");
            let guarded = Arc::new(crate::access::Guarded::new(server, policy));
            serve(listeners, guarded, net, auth, shutdown).await
        }
        None => serve(listeners, server, net, auth, shutdown).await,
    };
    for hook in hooks {
        hook.stop();
    }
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

fn start_webhooks(
    config: &Config,
    secrets: &Secrets,
    server: &Arc<Store>,
) -> Result<Vec<crate::webhook::Running>, String> {
    let mut running = Vec::new();
    let Some(dir) = &config.events.dir else {
        return Ok(running);
    };
    for w in &config.events.webhook {
        let mut timing = crate::webhook::Timing::default();
        if let Some(secs) = w.give_up_after_secs {
            timing.give_up_after = Duration::from_secs(secs);
        }
        let hook = crate::webhook::Webhook {
            name: w.name.clone(),
            url: w.url.clone(),
            repo: RepoId::new(&w.repo).map_err(|e| e.to_string())?,
            refs: w.refs.clone(),
            secret: w
                .secret_env
                .as_deref()
                .and_then(|var| secrets.named(var))
                .map(|s| s.as_bytes().to_vec()),
            paths: w.paths,
            from_beginning: w.start == "beginning",
        };
        let sender = Arc::new(crate::webhook::HttpSender::new(timing.request_timeout));
        let hook_name = hook.name.clone();
        running.push(
            crate::webhook::start(Arc::clone(server), hook, dir, sender, timing)
                .map_err(|e| format!("cannot start the webhook {hook_name}: {e}"))?,
        );
        tracing::info!(webhook = %w.name, repo = %w.repo, url = %w.url, "webhook running");
    }
    Ok(running)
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

/// Run a maintenance job over every changeset of a repository, a batch at a
/// time, reporting as it goes.
fn derive(
    config: &Config,
    secrets: &Secrets,
    what: Maintenance,
    kind: &str,
    repo: &str,
    batch: usize,
) -> ExitCode {
    let Ok(repo) = RepoId::new(repo) else {
        return usage_error(&format!("{repo:?} is not a valid repository name"));
    };
    let server = match open_stores(config, secrets) {
        Ok(server) => server,
        Err(e) => {
            eprintln!("graftwood-server: {e}");
            return ExitCode::FAILURE;
        }
    };
    let (mut after, mut checked, mut computed, mut missing, mut mismatched) = (0, 0, 0, 0, 0);
    loop {
        let step = match server.maintain(kind, what, &repo, after, batch) {
            Some(Ok(step)) => step,
            Some(Err(e)) => {
                eprintln!("graftwood-server: stopped after log position {after}: {e}");
                return ExitCode::FAILURE;
            }
            None => return usage_error("unknown derived-data kind"),
        };
        checked += step.progress.checked;
        computed += step.progress.computed;
        missing += step.missing;
        mismatched += step.mismatched;
        after = step.progress.scanned_to;
        eprintln!("{kind}: at log position {after}, {checked} changesets checked");
        if step.progress.complete {
            break;
        }
    }
    match what {
        Maintenance::Verify => {
            println!("{kind}: {checked} checked, {missing} missing, {mismatched} wrong");
            if missing + mismatched == 0 {
                ExitCode::SUCCESS
            } else {
                ExitCode::FAILURE
            }
        }
        _ => {
            println!("{kind}: {checked} checked, {computed} computed");
            ExitCode::SUCCESS
        }
    }
}
