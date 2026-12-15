//! Deciding who may connect.
//!
//! The hello carries opaque credentials. What they mean is up to the
//! [`Authenticator`] the server is built with. Real identity and
//! per-directory permissions are task 7.1 and 7.2. This is the hook they plug
//! into, with two simple implementations.

use std::fmt;

/// Why credentials were refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthError(pub String);

impl fmt::Display for AuthError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for AuthError {}

/// Checks the credentials a client presents in its hello.
pub trait Authenticator: Send + Sync {
    fn authenticate(&self, credentials: &[u8]) -> Result<(), AuthError>;
}

/// Lets every client in. For tests, local sockets, and servers that rely on
/// the network for access control.
#[derive(Clone, Copy, Debug, Default)]
pub struct AllowAll;

impl Authenticator for AllowAll {
    fn authenticate(&self, _credentials: &[u8]) -> Result<(), AuthError> {
        Ok(())
    }
}

/// Accepts clients that present one shared secret.
pub struct StaticToken {
    token: Vec<u8>,
}

impl StaticToken {
    pub fn new(token: impl Into<Vec<u8>>) -> Self {
        Self {
            token: token.into(),
        }
    }
}

impl fmt::Debug for StaticToken {
    /// Never prints the token.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("StaticToken(<redacted>)")
    }
}

impl Authenticator for StaticToken {
    fn authenticate(&self, credentials: &[u8]) -> Result<(), AuthError> {
        // Compare every byte whatever the early bytes say, so the time taken
        // does not reveal how much of a guess was right.
        let mut diff = credentials.len() ^ self.token.len();
        for i in 0..credentials.len().max(self.token.len()) {
            let a = credentials.get(i).copied().unwrap_or(0);
            let b = self.token.get(i).copied().unwrap_or(0);
            diff |= usize::from(a ^ b);
        }
        if diff == 0 {
            Ok(())
        } else {
            Err(AuthError("invalid credentials".into()))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn allow_all_allows_everything() {
        assert!(AllowAll.authenticate(b"").is_ok());
        assert!(AllowAll.authenticate(b"anything").is_ok());
    }

    #[test]
    fn a_static_token_must_match_exactly() {
        let auth = StaticToken::new("s3cret");
        assert!(auth.authenticate(b"s3cret").is_ok());
        for wrong in [
            &b""[..],
            b"s3cre",
            b"s3cret!",
            b"S3cret",
            b"s3creT",
            b"\0s3cret",
        ] {
            assert!(auth.authenticate(wrong).is_err(), "{wrong:?}");
        }
    }

    #[test]
    fn an_empty_token_still_requires_empty_credentials() {
        let auth = StaticToken::new("");
        assert!(auth.authenticate(b"").is_ok());
        assert!(auth.authenticate(b"x").is_err());
    }

    #[test]
    fn the_token_is_not_in_debug_output() {
        assert!(!format!("{:?}", StaticToken::new("hunter2")).contains("hunter2"));
    }
}
