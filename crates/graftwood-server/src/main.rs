//! The `graftwood-server` binary.
//!
//! Parses [`ServerConfig`] from the command line and environment, binds, and
//! serves until Ctrl-C or SIGTERM.

use std::io::Write;
use std::process::ExitCode;

use clap::Parser;
use graftwood_server::{Result, Server, ServerConfig, shutdown_signal};

#[tokio::main]
async fn main() -> ExitCode {
    match run(ServerConfig::parse()).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("graftwood-server: {error}");
            ExitCode::FAILURE
        }
    }
}

async fn run(config: ServerConfig) -> Result<()> {
    if let Some(command) = &config.command {
        return graftwood_server::run_command(command, &mut std::io::stdout());
    }
    let server = Server::bind(&config).await?;
    let tcp = config
        .listen
        .iter()
        .any(|listen| matches!(listen, graftwood_server::Listen::Tcp(_)));
    if tcp {
        say(format_args!(
            "graftwood-server listening on http://{}",
            server.local_addr()
        ));
    }
    for socket in server.sockets() {
        say(format_args!(
            "graftwood-server listening on unix:{}",
            socket.display()
        ));
    }
    if let Some(file) = &config.tokens_file {
        say(format_args!(
            "graftwood-server: requiring a token on every request ({}); the connection is not encrypted, so put TLS in front of any address other machines reach",
            file.display()
        ));
    } else if config.allow_remote_clients
        && config.listen.iter().any(|listen| {
            matches!(listen, graftwood_server::Listen::Tcp(addr) if !addr.ip().is_loopback())
        })
    {
        say(format_args!(
            "graftwood-server: listening for other machines; nothing identifies callers and the connection is not encrypted"
        ));
    }
    // A second line, so the first stays exactly what scripts read the
    // address from.
    match &config.data_dir {
        Some(dir) => say(format_args!(
            "graftwood-server: data directory {}",
            dir.display()
        )),
        None => say(format_args!(
            "graftwood-server: in memory, a restart starts empty"
        )),
    }
    server.serve(shutdown_signal()).await
}

/// Writes a line to standard output, and carries on if that fails.
///
/// `println!` panics when standard output is closed, so a script that reads the
/// address from the first line and then closes the pipe, or `graftwood-server |
/// head -1`, would kill a server that was serving fine.
fn say(line: std::fmt::Arguments<'_>) {
    let _ = writeln!(std::io::stdout(), "{line}");
}
