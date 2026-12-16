//! Which tier a process is, and which it may talk to.
//!
//! Tiering is strict so that failure domains stay separate (ADR 0042): a
//! daemon talks only to a cache and a cache only to a server. The tier a
//! process is announces itself in the handshake (`graftwood-cache 0.1.0`), and
//! whoever connects to it checks, every time it connects, that it reached the
//! tier it is supposed to reach. A daemon pointed at a server by mistake is
//! refused, not quietly allowed to put load on the tier above its neighbour.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Role {
    Server,
    Cache,
    Daemon,
}

impl Role {
    pub fn name(self) -> &'static str {
        match self {
            Self::Server => "server",
            Self::Cache => "cache",
            Self::Daemon => "daemon",
        }
    }

    /// What the process says about itself in the handshake.
    pub fn announcement(self) -> String {
        format!("graftwood-{} {}", self.name(), env!("CARGO_PKG_VERSION"))
    }

    /// The tier an announcement names, if it names one.
    pub fn from_announcement(text: &str) -> Option<Role> {
        let word = text.split_whitespace().next()?;
        [Self::Server, Self::Cache, Self::Daemon]
            .into_iter()
            .find(|r| word == format!("graftwood-{}", r.name()))
    }

    /// The only tier this one may ask for objects. A server has none.
    pub fn upstream(self) -> Option<Role> {
        match self {
            Self::Server => None,
            Self::Cache => Some(Self::Server),
            Self::Daemon => Some(Self::Cache),
        }
    }
}

impl fmt::Display for Role {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum TierError {
    /// A tier was configured with an upstream, but has none to have.
    NoUpstream(Role),
    /// The thing at the other end is not the tier it must be.
    WrongTier {
        me: Role,
        expected: Role,
        found: String,
    },
}

impl fmt::Display for TierError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NoUpstream(role) => write!(f, "a {role} has no upstream tier"),
            Self::WrongTier {
                me,
                expected,
                found,
            } => write!(
                f,
                "a {me} talks only to a {expected}, but the upstream announced itself as {found:?}; \
                 tiers are strict so that a failure in one cannot overwhelm another"
            ),
        }
    }
}

impl std::error::Error for TierError {}

/// Check that what `me` connected to is the tier above it.
pub fn check_upstream(me: Role, announced: &str) -> Result<(), TierError> {
    let expected = me.upstream().ok_or(TierError::NoUpstream(me))?;
    match Role::from_announcement(announced) {
        Some(found) if found == expected => Ok(()),
        _ => Err(TierError::WrongTier {
            me,
            expected,
            found: announced.to_owned(),
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn announcements_round_trip() {
        for role in [Role::Server, Role::Cache, Role::Daemon] {
            assert_eq!(Role::from_announcement(&role.announcement()), Some(role));
        }
        assert_eq!(
            Role::from_announcement("graftwood-cache"),
            Some(Role::Cache)
        );
        for other in [
            "",
            "nginx 1.2",
            "graftwood-proxy 1",
            "graftwood-servers 1",
            "GRAFTWOOD-SERVER 1",
        ] {
            assert_eq!(Role::from_announcement(other), None, "{other:?}");
        }
    }

    #[test]
    fn each_tier_may_only_talk_to_the_one_above() {
        assert_eq!(Role::Daemon.upstream(), Some(Role::Cache));
        assert_eq!(Role::Cache.upstream(), Some(Role::Server));
        assert_eq!(Role::Server.upstream(), None);
        assert!(check_upstream(Role::Cache, &Role::Server.announcement()).is_ok());
        assert!(check_upstream(Role::Daemon, &Role::Cache.announcement()).is_ok());
        // Skipping a tier, talking sideways, and talking to something else.
        for (me, found) in [
            (Role::Daemon, Role::Server.announcement()),
            (Role::Daemon, Role::Daemon.announcement()),
            (Role::Cache, Role::Cache.announcement()),
            (Role::Cache, Role::Daemon.announcement()),
            (Role::Cache, "something else".to_owned()),
        ] {
            let err = check_upstream(me, &found).unwrap_err();
            assert!(
                matches!(err, TierError::WrongTier { .. }),
                "{me} -> {found}"
            );
            assert!(err.to_string().contains("strict"));
        }
        assert_eq!(
            check_upstream(Role::Server, "graftwood-server 1"),
            Err(TierError::NoUpstream(Role::Server))
        );
    }
}
