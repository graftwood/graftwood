//! The one table of routes and what each needs.
//!
//! A route that is not here needs [`Need::Closed`], which nobody has, so a route added without a
//! rule is refused rather than served.

use axum::http::Method;

/// What a route requires of the token that calls it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Need {
    /// Any valid token.
    Anyone,
    /// The `read` scope.
    Read,
    /// The `write` scope.
    Write,
    /// A `land` scope; the handler then checks that it covers the ref.
    Land,
    /// No rule: refused.
    Closed,
}

/// The need of `method` on the route registered as `pattern`.
pub(crate) fn need(method: &Method, pattern: &str) -> Need {
    match (method.as_str(), pattern) {
        ("GET", "/v1/whoami") => Need::Anyone,
        (
            "GET",
            "/v1/refs"
            | "/v1/refs/{*name}"
            | "/v1/log"
            | "/v1/ancestry/is-ancestor"
            | "/v1/ancestry/merge-base"
            | "/v1/changesets/{id}"
            | "/v1/changesets/{id}/stat/{*path}"
            | "/v1/changesets/{id}/tree"
            | "/v1/changesets/{id}/tree/{*path}"
            | "/v1/changesets/{id}/files/{*path}"
            | "/v1/changesets/{id}/blame/{*path}",
        )
        | ("POST", "/v1/objects" | "/v1/diff") => Need::Read,
        (
            "POST",
            "/v1/blobs" | "/v1/changesets" | "/v1/changesets/chain" | "/v1/rebase" | "/v1/revert",
        ) => Need::Write,
        ("POST", "/v1/refs/{*name}" | "/v1/land") => Need::Land,
        _ => Need::Closed,
    }
}
