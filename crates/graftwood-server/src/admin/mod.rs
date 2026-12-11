//! The `graftwood-server tokens` commands: create, list, and revoke the tokens a closed server
//! accepts, by editing the tokens file (`docs/specs/graftwood-access-control.md`).

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use crate::auth::{self, Kind, NewToken, Scope, Selector};
use crate::config::{TokenAction, TokenKind};
use crate::{Error, Result};

/// Runs one `tokens` action, writing what it has to say to `out`.
///
/// # Errors
///
/// Returns [`Error::Tokens`] for an invalid argument, an unusable file, or a revoke that
/// matches nothing.
pub(crate) fn run(action: &TokenAction, out: &mut impl Write) -> Result<()> {
    match action {
        TokenAction::Create {
            file,
            principal,
            kind,
            scope,
            path,
            expires,
        } => {
            let scopes = scope
                .iter()
                .map(|text| Scope::parse(text).map_err(|message| fail(file, message)))
                .collect::<Result<Vec<_>>>()?;
            let spec = NewToken {
                principal: principal.clone(),
                kind: match kind {
                    TokenKind::User => Kind::User,
                    TokenKind::Agent => Kind::Agent,
                    TokenKind::Service => Kind::Service,
                },
                scopes,
                paths: path.clone(),
                lifetime: lifetime(file, expires)?,
            };
            let token = auth::create(file, &spec, auth::now_ms())?;
            // The token is the only thing on standard output, and it is shown once.
            writeln!(out, "{token}").map_err(|error| fail(file, error))
        }
        TokenAction::List { file } => {
            for entry in auth::load(file)? {
                let scopes: Vec<String> = entry.scopes.iter().map(Scope::render).collect();
                writeln!(
                    out,
                    "{}\t{} ({})\t{}\tpaths={}\texpires={}",
                    entry.id,
                    entry.principal.id,
                    entry.principal.kind.as_str(),
                    scopes.join(","),
                    if entry.paths.is_empty() {
                        "-".to_owned()
                    } else {
                        entry.paths.join(",")
                    },
                    entry.expires,
                )
                .map_err(|error| fail(file, error))?;
            }
            Ok(())
        }
        TokenAction::Revoke {
            file,
            id,
            principal,
        } => {
            let selector = match (id, principal) {
                (Some(id), None) => Selector::Id(id.clone()),
                (None, Some(principal)) => Selector::Principal(principal.clone()),
                _ => return Err(fail(file, "name one token id, or --principal")),
            };
            let removed = auth::revoke(file, &selector)?;
            writeln!(out, "revoked {removed}").map_err(|error| fail(file, error))
        }
    }
}

fn fail(path: &Path, message: impl std::fmt::Display) -> Error {
    Error::Tokens {
        path: path.to_owned(),
        message: message.to_string(),
    }
}

/// Parses `30d`, `12h`, `90m`, or `45s`.
fn lifetime(file: &Path, text: &str) -> Result<Duration> {
    let (digits, unit) = text.split_at(text.len().saturating_sub(1));
    let seconds_per = match unit {
        "d" => 86_400,
        "h" => 3_600,
        "m" => 60,
        "s" => 1,
        _ => 0,
    };
    match digits.parse::<u64>() {
        Ok(count) if seconds_per > 0 => Ok(Duration::from_secs(count.saturating_mul(seconds_per))),
        _ => Err(fail(
            file,
            format!("{text:?} is not a lifetime: use a number and d, h, m, or s, such as 30d"),
        )),
    }
}

#[cfg(test)]
mod test;
