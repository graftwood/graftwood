//! `gw login`, `gw logout`, and `gw whoami`: the tokens a server that requires them is given.

use std::io::{Read, Write};

use graftwood_core::WhoAmI;

use super::{Cli, emit};
use crate::credentials;
use crate::{Error, Result};

/// The most a token read from standard input may be: far past any real one.
const MAX_TOKEN: u64 = 4096;

/// What a server answered `whoami`, as a line of text.
pub(super) fn describe(who: &WhoAmI) -> String {
    let name = match &who.principal {
        Some(principal) => format!("{} ({})", principal.id, principal.kind),
        None => "anyone: this server does not require a token".to_owned(),
    };
    let mut parts = vec![format!("{name}; scopes {}", who.scopes.join(", "))];
    if !who.paths.is_empty() {
        parts.push(format!(
            "may create changesets under {}",
            who.paths.join(", ")
        ));
    }
    if let Some(expires) = who.expires {
        parts.push(format!("expires at {expires} ms since the epoch"));
    }
    parts.join("; ")
}

fn unusable(message: &str) -> Error {
    Error::Credentials {
        path: credentials::file_path().unwrap_or_default(),
        message: message.to_owned(),
    }
}

/// Runs `gw login`: reads a token from `input`, checks it with the server, and stores it under the
/// remote it was asked for: `--server https://host/acme/demo` for one repository, `--server https://host`
/// for every repository on a host.
pub(super) fn print_login(cli: &Cli, input: &mut impl Read, out: &mut impl Write) -> Result<()> {
    let server = cli.server();
    let mut text = String::new();
    input
        .take(MAX_TOKEN)
        .read_to_string(&mut text)
        .map_err(|error| unusable(&error.to_string()))?;
    let token = text.trim();
    if token.is_empty() {
        return Err(unusable(
            "no token on standard input; pipe it in, as in `gw login < token-file`",
        ));
    }
    // The server is asked with this token and no other.
    let client = cli.link().client(&server).with_token(token);
    let who = client.whoami()?;
    let (Some(path), Some(key)) = (credentials::file_path(), credentials::remote_key(&server))
    else {
        return Err(unusable("there is no home directory to keep a token in"));
    };
    credentials::store_in(&path, &key, token)?;
    writeln!(out, "logged in to {server} as {}", describe(&who)).map_err(Error::Output)
}

/// Runs `gw logout`: removes the token that would be sent to the server, which may be one stored for
/// the host, not for this repository, and says which.
pub(super) fn print_logout(cli: &Cli, out: &mut impl Write) -> Result<()> {
    let server = cli.server();
    let (Some(path), Some(remote)) = (credentials::file_path(), credentials::remote_key(&server))
    else {
        return Err(unusable("there is no home directory to keep a token in"));
    };
    let line = match credentials::matching_key_in(&path, &remote)? {
        Some(key) => {
            credentials::remove_in(&path, &key)?;
            if key == remote {
                format!("logged out of {server}")
            } else {
                format!("logged out of {server} (the token was stored for {key})")
            }
        }
        None => format!("no token was stored for {server}"),
    };
    writeln!(out, "{line}").map_err(Error::Output)
}

/// Runs `gw whoami`.
pub(super) fn print_whoami(cli: &Cli, out: &mut impl Write) -> Result<()> {
    let server = cli.server();
    let who = cli.client(&server).whoami()?;
    if cli.json {
        // A derived `Serialize` of plain strings and numbers cannot fail.
        return emit(out, &serde_json::to_value(&who).unwrap_or_default());
    }
    writeln!(out, "{}", describe(&who)).map_err(Error::Output)
}
