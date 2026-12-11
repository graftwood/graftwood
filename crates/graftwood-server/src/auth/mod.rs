//! Access control: who may call the server and what they may do
//! (`docs/specs/graftwood-access-control.md`).
//!
//! A server given a tokens file is **closed**: [`guard`] answers `401` unless the request carries a
//! `Bearer` token the file knows and that has not expired, and `403` unless the token's scopes allow the
//! route, as the one table in [`rules`] says. A server given none is **open**, and every caller may
//! do everything. The handler of a route whose rule depends on its body, a ref's name or a changeset's
//! paths, asks the [`Caller`] it is given.

mod rules;
mod tokens;
mod types;

use std::sync::Arc;

use axum::extract::{MatchedPath, Request, State};
use axum::http::header;
use axum::middleware::Next;
use axum::response::{IntoResponse, Response};

use self::rules::{Need, need};
pub(crate) use self::tokens::{NewToken, Selector, Tokens, create, load, now_ms, revoke};
pub(crate) use self::types::{Entry, Kind, Scope};
use crate::ApiError;

/// The server's side of access control: open, or a set of tokens.
#[derive(Debug, Clone)]
pub(crate) struct Auth {
    tokens: Option<Arc<Tokens>>,
}

impl Auth {
    pub(crate) fn open() -> Self {
        Self { tokens: None }
    }

    pub(crate) fn closed(tokens: Tokens) -> Self {
        Self {
            tokens: Some(Arc::new(tokens)),
        }
    }
}

/// Who is calling, as the middleware found out.
#[derive(Debug, Clone)]
pub(crate) enum Caller {
    /// The server requires no token.
    Open,
    /// A valid token.
    Token(Arc<Entry>),
}

impl Caller {
    /// The token's entry, `None` for an open server.
    pub(crate) fn entry(&self) -> Option<&Entry> {
        match self {
            Self::Open => None,
            Self::Token(entry) => Some(entry),
        }
    }

    /// Refuses a token that cannot move `ref_name`.
    pub(crate) fn may_land(&self, ref_name: &str) -> Result<(), ApiError> {
        match self.entry() {
            Some(entry) if !entry.may_land(ref_name) => Err(denied(
                entry,
                &format!("the scope land:{ref_name} (or a pattern that covers it)"),
            )),
            _ => Ok(()),
        }
    }

    /// Refuses a token that is limited to paths, for the calls that replay changes it did not write.
    pub(crate) fn must_be_unlimited(&self, call: &str) -> Result<(), ApiError> {
        match self.entry() {
            Some(entry) if !entry.paths.is_empty() => Err(denied(
                entry,
                &format!("no path limit to {call}: its changes cannot be checked against one"),
            )),
            _ => Ok(()),
        }
    }

    /// Refuses a token whose path limit does not cover every one of `paths`.
    pub(crate) fn may_change<'a>(
        &self,
        paths: impl IntoIterator<Item = &'a str>,
    ) -> Result<(), ApiError> {
        let Some(entry) = self.entry() else {
            return Ok(());
        };
        for path in paths {
            if !entry.covers(path) {
                return Err(ApiError::PermissionDenied(format!(
                    "token {} may only change paths under {}, not {path}",
                    entry.id,
                    entry.paths.join(", ")
                )));
            }
        }
        Ok(())
    }

    /// The principal to record on a changeset, on a closed server.
    pub(crate) fn principal(&self) -> Option<&str> {
        self.entry().map(|entry| entry.principal.id.as_str())
    }
}

fn denied(entry: &Entry, what: &str) -> ApiError {
    ApiError::PermissionDenied(format!("token {} needs {what}", entry.id))
}

/// The middleware: finds the caller, refuses what its token may not do, and hands the caller to the
/// handler. It runs before the body is read.
pub(crate) async fn guard(
    State(auth): State<Auth>,
    matched: Option<MatchedPath>,
    mut request: Request,
    next: Next,
) -> Response {
    let Some(tokens) = &auth.tokens else {
        request.extensions_mut().insert(Caller::Open);
        return next.run(request).await;
    };
    let Some(entry) = bearer(&request).and_then(|token| tokens.find(token)) else {
        return ApiError::Unauthenticated.into_response();
    };
    let pattern = matched.as_ref().map_or("", MatchedPath::as_str);
    let allowed = match need(request.method(), pattern) {
        Need::Anyone => Ok(()),
        Need::Read => entry.may_read().then_some(()).ok_or("the scope read"),
        Need::Write => entry.may_write().then_some(()).ok_or("the scope write"),
        Need::Land => entry
            .may_land_somewhere()
            .then_some(())
            .ok_or("a land scope"),
        Need::Closed => Err("a rule this server does not have for this route"),
    };
    if let Err(what) = allowed {
        return denied(&entry, what).into_response();
    }
    request.extensions_mut().insert(Caller::Token(entry));
    next.run(request).await
}

/// The token in `Authorization: Bearer TOKEN`.
fn bearer(request: &Request) -> Option<&str> {
    let value = request
        .headers()
        .get(header::AUTHORIZATION)?
        .to_str()
        .ok()?;
    let (scheme, token) = value.split_once(' ')?;
    (scheme.eq_ignore_ascii_case("bearer") && !token.is_empty()).then_some(token.trim())
}

#[cfg(test)]
mod test;
