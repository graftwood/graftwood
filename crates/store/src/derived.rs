//! Storage for derived data: values computed from changesets (blame, path
//! history, skip lists) and written back so they are computed once.

use graftwood_core::{ChangesetId, RepoId};

use crate::error::StoreError;

/// Longest allowed derived-data kind name, in bytes.
pub const MAX_DERIVED_KIND_LEN: usize = 64;

/// Check a derived-data kind name: 1 to 64 bytes of `a-z`, `0-9`, `_` and
/// `-`, starting with a letter or digit.
pub fn validate_derived_kind(kind: &str) -> Result<(), StoreError> {
    let bytes = kind.as_bytes();
    let ok = !bytes.is_empty()
        && bytes.len() <= MAX_DERIVED_KIND_LEN
        && (bytes[0].is_ascii_lowercase() || bytes[0].is_ascii_digit())
        && bytes
            .iter()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'_' | b'-'));
    if ok {
        Ok(())
    } else {
        Err(StoreError::InvalidDerivedKind(kind.to_owned()))
    }
}

/// Values keyed by repository, kind, version and changeset.
///
/// `kind` names the type of derived data and `version` changes whenever its
/// computation does, so values from different versions coexist while a new
/// version is backfilled. Values are opaque bytes to the store. Writing a key
/// that exists replaces the value, since recomputing is expected to give the
/// same bytes.
pub trait DerivedStore: Send + Sync {
    fn get(
        &self,
        repo: &RepoId,
        kind: &str,
        version: u32,
        id: &ChangesetId,
    ) -> Result<Option<Vec<u8>>, StoreError>;

    fn put(
        &self,
        repo: &RepoId,
        kind: &str,
        version: u32,
        id: &ChangesetId,
        value: &[u8],
    ) -> Result<(), StoreError>;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kind_names() {
        for ok in [
            "blame",
            "path-history",
            "skip_list",
            "v2",
            "0abc",
            &"a".repeat(64),
        ] {
            assert!(validate_derived_kind(ok).is_ok(), "{ok}");
        }
        for bad in [
            "",
            "Blame",
            "-x",
            "_x",
            "a/b",
            "a b",
            "a.b",
            "é",
            &"a".repeat(65),
        ] {
            assert!(validate_derived_kind(bad).is_err(), "{bad}");
        }
    }
}
