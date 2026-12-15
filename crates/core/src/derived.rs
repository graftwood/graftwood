//! Derived data: everything not part of a changeset (blame, path history,
//! commit-graph skip lists, ...). Each type is computed recursively from its
//! parents' values and may be eager or deferred.

use crate::changeset::{Changeset, ChangesetId};

pub trait DerivedData: Sized {
    /// Derive this changeset's value from its parents' derived values.
    fn derive(id: ChangesetId, changeset: &Changeset, parents: &[Self]) -> Self;
}
