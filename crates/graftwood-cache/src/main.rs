//! The `graftwood-cache` binary.

use std::io::Write;
use std::process::ExitCode;

use clap::Parser;
use graftwood_cache::{Cache, CacheConfig, Result, shutdown_signal};

#[tokio::main]
async fn main() -> ExitCode {
    match run(CacheConfig::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("graftwood-cache: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(config: CacheConfig) -> Result<()> {
    let cache = Cache::bind(&config).await?;
    let tcp = config
        .listen
        .iter()
        .any(|listen| matches!(listen, graftwood_listen::Listen::Tcp(_)));
    if tcp {
        say(format_args!(
            "graftwood-cache listening on http://{}",
            cache.local_addr()
        ));
    }
    for socket in cache.sockets() {
        say(format_args!(
            "graftwood-cache listening on unix:{}",
            socket.display()
        ));
    }
    say(format_args!(
        "graftwood-cache: fetching from {}",
        config.upstream
    ));
    cache.serve(shutdown_signal()).await
}

/// Writes a line to standard output, and carries on if that fails.
fn say(line: std::fmt::Arguments<'_>) {
    let _ = writeln!(std::io::stdout(), "{line}");
}
