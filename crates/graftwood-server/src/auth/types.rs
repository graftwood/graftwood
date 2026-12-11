//! Principals, scopes, and the entry a token file keeps for each token.

use serde::{Deserialize, Serialize};

/// What kind of caller a token names.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Kind {
    User,
    Agent,
    Service,
}

impl Kind {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            Self::User => "user",
            Self::Agent => "agent",
            Self::Service => "service",
        }
    }
}

/// Who a token names.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Principal {
    pub(crate) id: String,
    pub(crate) kind: Kind,
}

/// The refs a `land` scope covers: one name, everything under a prefix, or every ref.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RefPattern(String);

impl RefPattern {
    /// Parses `*`, `prefix/*`, or an exact name.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        let body = text.strip_suffix("/*").unwrap_or(text);
        let bad = text.is_empty()
            || body.is_empty()
            || (text != "*" && body.contains('*'))
            || text.chars().any(char::is_whitespace);
        if bad {
            return Err(format!(
                "{text:?} is not a ref pattern: use a name, a prefix ending in /*, or *"
            ));
        }
        Ok(Self(text.to_owned()))
    }

    pub(crate) fn matches(&self, name: &str) -> bool {
        match self.0.strip_suffix("/*") {
            _ if self.0 == "*" => true,
            Some(prefix) => name
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('/')),
            None => self.0 == name,
        }
    }

    pub(crate) fn as_str(&self) -> &str {
        &self.0
    }
}

/// One thing a token may do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Scope {
    Read,
    Write,
    Land(RefPattern),
}

impl Scope {
    /// Parses `read`, `write`, or `land:PATTERN`.
    pub(crate) fn parse(text: &str) -> Result<Self, String> {
        match text {
            "read" => Ok(Self::Read),
            "write" => Ok(Self::Write),
            other => match other.strip_prefix("land:") {
                Some(pattern) => Ok(Self::Land(RefPattern::parse(pattern)?)),
                None => Err(format!(
                    "{text:?} is not a scope: use read, write, or land:PATTERN"
                )),
            },
        }
    }

    pub(crate) fn render(&self) -> String {
        match self {
            Self::Read => "read".to_owned(),
            Self::Write => "write".to_owned(),
            Self::Land(pattern) => format!("land:{}", pattern.as_str()),
        }
    }
}

impl Serialize for Scope {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.render())
    }
}

impl<'de> Deserialize<'de> for Scope {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).map_err(serde::de::Error::custom)
    }
}

/// A token as its file keeps it: everything but the secret.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Entry {
    /// The first 12 hex characters of `hash`: a name that is safe to show.
    pub(crate) id: String,
    /// The BLAKE3 hash of the token, hex.
    pub(crate) hash: String,
    pub(crate) principal: Principal,
    pub(crate) scopes: Vec<Scope>,
    /// Path prefixes the token may create changesets under; empty is no limit.
    #[serde(default)]
    pub(crate) paths: Vec<String>,
    /// Milliseconds since the epoch.
    pub(crate) expires: u64,
    /// Milliseconds since the epoch.
    pub(crate) created: u64,
}

impl Entry {
    pub(crate) fn may_read(&self) -> bool {
        self.scopes.contains(&Scope::Read)
    }

    pub(crate) fn may_write(&self) -> bool {
        self.scopes.contains(&Scope::Write)
    }

    /// Whether any `land` scope is held, whatever its pattern.
    pub(crate) fn may_land_somewhere(&self) -> bool {
        self.scopes
            .iter()
            .any(|scope| matches!(scope, Scope::Land(_)))
    }

    /// Whether a `land` scope covers the ref `name`.
    pub(crate) fn may_land(&self, name: &str) -> bool {
        self.scopes
            .iter()
            .any(|scope| matches!(scope, Scope::Land(pattern) if pattern.matches(name)))
    }

    /// Whether `path` is one of the limit's prefixes or below one, by whole components; always
    /// true for a token with no limit.
    pub(crate) fn covers(&self, path: &str) -> bool {
        self.paths.is_empty()
            || self.paths.iter().any(|prefix| {
                path == prefix
                    || path
                        .strip_prefix(prefix.as_str())
                        .is_some_and(|rest| rest.starts_with('/'))
            })
    }
}
