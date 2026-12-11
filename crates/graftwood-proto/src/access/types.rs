//! The access-control payloads.

use serde::{Deserialize, Serialize};

/// Who a token names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct PrincipalInfo {
    /// The principal's name, such as `ci-bot`.
    pub id: String,
    /// `user`, `agent`, or `service`.
    pub kind: String,
}

impl PrincipalInfo {
    /// Builds a principal.
    #[must_use]
    pub fn new(id: impl Into<String>, kind: impl Into<String>) -> Self {
        Self {
            id: id.into(),
            kind: kind.into(),
        }
    }
}

/// The answer to `GET /v1/whoami`: what the token it was sent with may do.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub struct WhoAmI {
    /// Who the token names; absent on a server that does not require tokens.
    pub principal: Option<PrincipalInfo>,
    /// The token's scopes, as `read`, `write`, and `land:PATTERN`.
    pub scopes: Vec<String>,
    /// The path prefixes it is limited to when it creates changesets; empty when it is not limited.
    pub paths: Vec<String>,
    /// When it expires, in milliseconds since the epoch; absent on a server that does not
    /// require tokens.
    pub expires: Option<u64>,
}

impl WhoAmI {
    /// Builds an answer.
    #[must_use]
    pub fn new(
        principal: Option<PrincipalInfo>,
        scopes: Vec<String>,
        paths: Vec<String>,
        expires: Option<u64>,
    ) -> Self {
        Self {
            principal,
            scopes,
            paths,
            expires,
        }
    }

    /// What a server that requires no token answers: everyone may do everything.
    #[must_use]
    pub fn open() -> Self {
        Self::new(
            None,
            vec!["read".into(), "write".into(), "land:*".into()],
            vec![],
            None,
        )
    }
}
