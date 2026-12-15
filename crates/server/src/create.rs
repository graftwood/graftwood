//! Creating changesets on the server (task 3.2).
//!
//! There is no push. A client uploads the blobs it needs (see
//! [`Server::upload_blob`]) and then asks the server to create a changeset that
//! names them. The server checks everything before storing anything:
//!
//! 1. the request is within the configured limits,
//! 2. the fields are consistent (no repeated parent, no path changed twice),
//! 3. every parent exists,
//! 4. every blob the changes refer to has been uploaded, and
//! 5. the changes apply to the tree at the first parent (ADR 0015).
//!
//! Only then is the changeset appended to the log, and its resulting tree is
//! cached. A request that fails any check leaves no trace.
//!
//! A changeset's ID is the hash of its contents, including the timestamp the
//! client supplies, so creating the same request twice is a no-op that returns
//! the same ID (task 3.3).

use graftwood_core::{Change, Changeset, ChangesetId, RepoId};
use graftwood_store::{BlobStore, ChangesetLog, MetaStore};

use crate::{Server, ServerError};

/// What a client sends to create a changeset.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewChangeset {
    /// The first parent is the diff base. Further parents are merge parents.
    pub parents: Vec<ChangesetId>,
    /// The paths this changeset touches, relative to the first parent.
    pub changes: Vec<Change>,
    pub author: String,
    pub message: String,
    /// Seconds since the Unix epoch, chosen by the client. It is part of the
    /// changeset's identity, so a client that retries a request must send the
    /// same value.
    pub timestamp_secs: i64,
}

/// The result of creating a changeset.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct CreatedChangeset {
    pub id: ChangesetId,
    /// Position in the repository's changeset log.
    pub seq: u64,
    /// False if an identical changeset already existed.
    pub is_new: bool,
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    fn check_new_changeset_limits(&self, new: &NewChangeset) -> Result<(), ServerError> {
        let limits = self.limits();
        if new.parents.len() > limits.max_parents {
            return Err(ServerError::TooMany {
                what: "parents",
                limit: limits.max_parents,
                got: new.parents.len(),
            });
        }
        if new.changes.len() > limits.max_changes_per_changeset {
            return Err(ServerError::TooMany {
                what: "changes",
                limit: limits.max_changes_per_changeset,
                got: new.changes.len(),
            });
        }
        if new.message.len() > limits.max_message_bytes {
            return Err(ServerError::TooLong {
                what: "message",
                limit: limits.max_message_bytes,
                got: new.message.len(),
            });
        }
        if new.author.len() > limits.max_author_bytes {
            return Err(ServerError::TooLong {
                what: "author",
                limit: limits.max_author_bytes,
                got: new.author.len(),
            });
        }
        Ok(())
    }

    /// Create a changeset, or return the identical one that already exists.
    pub fn create_changeset(
        &self,
        repo: &RepoId,
        new: NewChangeset,
    ) -> Result<CreatedChangeset, ServerError> {
        self.check_new_changeset_limits(&new)?;
        let changeset = Changeset::new(
            new.parents,
            new.changes,
            new.author,
            new.message,
            new.timestamp_secs,
        )
        .map_err(ServerError::InvalidChangeset)?;
        self.store_changeset(repo, &changeset)
    }

    /// Validate and append an assembled changeset. Shared by every operation
    /// that makes one (creating, merging, rebasing, reverting), so they all
    /// obey the same rules.
    pub(crate) fn store_changeset(
        &self,
        repo: &RepoId,
        changeset: &Changeset,
    ) -> Result<CreatedChangeset, ServerError> {
        let id = changeset.id();

        // An identical changeset already exists: nothing to check or write.
        if ChangesetLog::contains(self.meta(), repo, &id)? {
            let appended = self.meta().append(repo, changeset)?;
            return Ok(CreatedChangeset {
                id,
                seq: appended.entry.seq,
                is_new: false,
            });
        }

        for parent in changeset.parents() {
            if !ChangesetLog::contains(self.meta(), repo, parent)? {
                return Err(ServerError::MissingChangeset(*parent));
            }
        }

        let mut checked = std::collections::HashSet::new();
        for change in changeset.changes() {
            if let Change::Upsert { blob, .. } = change
                && checked.insert(*blob)
                && !self.blobs().contains(repo, blob)?
            {
                return Err(ServerError::MissingBlob(*blob));
            }
        }

        let base = match changeset.first_parent() {
            Some(parent) => Some(self.tree_at(repo, parent)?),
            None => None,
        };
        let root = self.apply_changes(repo, base, changeset.changes())?;

        let appended = self.meta().append(repo, changeset)?;
        self.cache_root(repo, &id, &root)?;
        Ok(CreatedChangeset {
            id,
            seq: appended.entry.seq,
            is_new: appended.is_new,
        })
    }
}

#[cfg(test)]
mod tests {
    use graftwood_core::{BlobId, ChangesetError, FileMode};
    use graftwood_store::{AncestryIndex, ChangesetLog};

    use super::*;
    use crate::testutil::*;
    use crate::{ChangeError, InMemoryServer, Limits};

    /// Upload `content` and return a change that creates `p` with it.
    fn upload(server: &InMemoryServer, p: &str, content: &str) -> Change {
        let id = server
            .upload_blob(&repo(), content.as_bytes().to_vec())
            .unwrap();
        Change::Upsert {
            path: path(p),
            blob: id,
            mode: FileMode::Regular,
        }
    }

    fn request(parents: &[ChangesetId], changes: Vec<Change>, message: &str) -> NewChangeset {
        NewChangeset {
            parents: parents.to_vec(),
            changes,
            author: "Ada <ada@example.com>".into(),
            message: message.into(),
            timestamp_secs: 1_700_000_000,
        }
    }

    fn log_len(server: &InMemoryServer) -> usize {
        server.meta().scan(&repo(), 0, 1000).unwrap().len()
    }

    #[test]
    fn creates_a_root_changeset_and_its_tree() {
        let server = InMemoryServer::in_memory();
        let changes = vec![
            upload(&server, "src/main.rs", "fn main() {}"),
            upload(&server, "README", "hi"),
        ];
        let created = server
            .create_changeset(&repo(), request(&[], changes, "first"))
            .unwrap();
        assert!(created.is_new);
        assert_eq!(created.seq, 1);

        let stored = server
            .find_changeset(&repo(), &created.id)
            .unwrap()
            .unwrap();
        assert_eq!(stored.message(), "first");
        assert_eq!(stored.id(), created.id);

        // The tree is available, and the blobs it names read back.
        let files = server.files_at(&repo(), &created.id).unwrap();
        assert_eq!(
            files.iter().map(|(p, _)| p.as_str()).collect::<Vec<_>>(),
            ["README", "src/main.rs"]
        );
        let readme = BlobStore::get(server.blobs(), &repo(), &files[0].1.blob)
            .unwrap()
            .unwrap();
        assert_eq!(readme.content(), b"hi");
        assert!(server.cached_root(&repo(), &created.id).unwrap().is_some());
    }

    #[test]
    fn a_child_changeset_builds_on_its_parent() {
        let server = InMemoryServer::in_memory();
        let a = upload(&server, "a.txt", "one");
        let first = server
            .create_changeset(&repo(), request(&[], vec![a], "first"))
            .unwrap();
        let b = upload(&server, "b.txt", "two");
        let second = server
            .create_changeset(
                &repo(),
                request(&[first.id], vec![b, delete("a.txt")], "second"),
            )
            .unwrap();
        assert_eq!(second.seq, 2);
        assert_eq!(
            server.meta().generation(&repo(), &second.id).unwrap(),
            Some(2)
        );
        let paths: Vec<String> = listing(&server, &second.id)
            .into_iter()
            .map(|(p, _)| p)
            .collect();
        assert_eq!(paths, ["b.txt"]);
    }

    #[test]
    fn a_merge_changeset_records_both_parents() {
        let server = InMemoryServer::in_memory();
        let a = server
            .create_changeset(&repo(), request(&[], vec![upload(&server, "a", "1")], "a"))
            .unwrap();
        let b = server
            .create_changeset(&repo(), request(&[], vec![upload(&server, "b", "2")], "b"))
            .unwrap();
        let merge = server
            .create_changeset(
                &repo(),
                request(&[a.id, b.id], vec![upload(&server, "b", "2")], "merge"),
            )
            .unwrap();
        let stored = server.find_changeset(&repo(), &merge.id).unwrap().unwrap();
        assert_eq!(stored.parents(), [a.id, b.id]);
    }

    #[test]
    fn a_missing_blob_is_refused_and_nothing_is_stored() {
        let server = InMemoryServer::in_memory();
        let never_uploaded = BlobId::of(b"never uploaded");
        let change = Change::Upsert {
            path: path("f"),
            blob: never_uploaded,
            mode: FileMode::Regular,
        };
        let err = server
            .create_changeset(&repo(), request(&[], vec![change], "x"))
            .unwrap_err();
        assert!(
            matches!(err, ServerError::MissingBlob(id) if id == never_uploaded),
            "{err}"
        );
        assert_eq!(log_len(&server), 0);
    }

    #[test]
    fn blobs_uploaded_to_another_repository_do_not_count() {
        let server = InMemoryServer::in_memory();
        let elsewhere = RepoId::new("elsewhere").unwrap();
        let id = server
            .upload_blob(&elsewhere, b"over there".to_vec())
            .unwrap();
        let change = Change::Upsert {
            path: path("f"),
            blob: id,
            mode: FileMode::Regular,
        };
        assert!(matches!(
            server.create_changeset(&repo(), request(&[], vec![change], "x")),
            Err(ServerError::MissingBlob(_))
        ));
    }

    #[test]
    fn a_missing_parent_is_refused() {
        let server = InMemoryServer::in_memory();
        let ghost = ChangesetId::from_bytes([7; 32]);
        let err = server
            .create_changeset(&repo(), request(&[ghost], vec![], "orphan"))
            .unwrap_err();
        assert!(
            matches!(err, ServerError::MissingChangeset(id) if id == ghost),
            "{err}"
        );
        assert_eq!(log_len(&server), 0);
    }

    #[test]
    fn changes_that_do_not_apply_are_refused() {
        let server = InMemoryServer::in_memory();
        let first = server
            .create_changeset(
                &repo(),
                request(&[], vec![upload(&server, "f", "x")], "first"),
            )
            .unwrap();

        let err = server
            .create_changeset(
                &repo(),
                request(&[first.id], vec![delete("not there")], "bad"),
            )
            .unwrap_err();
        assert!(
            matches!(err, ServerError::InvalidChange(ChangeError::MissingPath(_))),
            "{err}"
        );

        let err = server
            .create_changeset(
                &repo(),
                request(&[first.id], vec![upload(&server, "f/inside", "y")], "bad"),
            )
            .unwrap_err();
        assert!(
            matches!(
                err,
                ServerError::InvalidChange(ChangeError::NotADirectory(_))
            ),
            "{err}"
        );
        assert_eq!(log_len(&server), 1, "only the first changeset exists");
    }

    #[test]
    fn inconsistent_fields_are_refused() {
        let server = InMemoryServer::in_memory();
        let a = upload(&server, "p", "1");
        let b = upload(&server, "p", "2");
        let err = server
            .create_changeset(&repo(), request(&[], vec![a, b], "same path twice"))
            .unwrap_err();
        assert!(
            matches!(
                err,
                ServerError::InvalidChangeset(ChangesetError::DuplicatePath(_))
            ),
            "{err}"
        );

        let root = server
            .create_changeset(
                &repo(),
                request(&[], vec![upload(&server, "x", "x")], "root"),
            )
            .unwrap();
        let err = server
            .create_changeset(&repo(), request(&[root.id, root.id], vec![], "twice"))
            .unwrap_err();
        assert!(
            matches!(
                err,
                ServerError::InvalidChangeset(ChangesetError::DuplicateParent(_))
            ),
            "{err}"
        );
    }

    #[test]
    fn limits_are_enforced() {
        let server = InMemoryServer::in_memory().with_limits(Limits {
            max_changes_per_changeset: 2,
            max_message_bytes: 5,
            max_author_bytes: 4,
            max_parents: 1,
            ..Limits::default()
        });
        let a = upload(&server, "a", "1");
        let b = upload(&server, "b", "2");
        let c = upload(&server, "c", "3");
        let ok = |message: &str| NewChangeset {
            message: message.into(),
            author: "ada".into(),
            ..request(&[], vec![a.clone(), b.clone()], "")
        };

        assert!(server.create_changeset(&repo(), ok("fine")).is_ok());
        assert!(matches!(
            server.create_changeset(&repo(), request(&[], vec![a.clone(), b.clone(), c], "x")),
            Err(ServerError::TooMany {
                what: "changes",
                limit: 2,
                got: 3
            })
        ));
        assert!(matches!(
            server.create_changeset(&repo(), ok("too long")),
            Err(ServerError::TooLong {
                what: "message",
                ..
            })
        ));
        assert!(matches!(
            server.create_changeset(
                &repo(),
                NewChangeset {
                    author: "adalovelace".into(),
                    ..ok("ok")
                }
            ),
            Err(ServerError::TooLong { what: "author", .. })
        ));
        let ghost = ChangesetId::from_bytes([1; 32]);
        assert!(matches!(
            server.create_changeset(&repo(), request(&[ghost, ghost], vec![], "x")),
            Err(ServerError::TooMany {
                what: "parents",
                ..
            })
        ));
    }

    #[test]
    fn creating_the_same_changeset_twice_returns_the_same_one() {
        let server = InMemoryServer::in_memory();
        let changes = vec![upload(&server, "f", "x")];
        let first = server
            .create_changeset(&repo(), request(&[], changes.clone(), "same"))
            .unwrap();
        let again = server
            .create_changeset(&repo(), request(&[], changes, "same"))
            .unwrap();
        assert!(first.is_new && !again.is_new);
        assert_eq!((first.id, first.seq), (again.id, again.seq));
        assert_eq!(log_len(&server), 1);
    }

    #[test]
    fn only_the_first_parents_tree_is_checked_against() {
        let server = InMemoryServer::in_memory();
        let a = server
            .create_changeset(
                &repo(),
                request(&[], vec![upload(&server, "only-on-a", "1")], "a"),
            )
            .unwrap();
        let b = server
            .create_changeset(
                &repo(),
                request(&[], vec![upload(&server, "only-on-b", "2")], "b"),
            )
            .unwrap();
        // Deleting a path that exists only on the second parent is invalid:
        // changes are relative to the first.
        let err = server
            .create_changeset(
                &repo(),
                request(&[a.id, b.id], vec![delete("only-on-b")], "m"),
            )
            .unwrap_err();
        assert!(
            matches!(err, ServerError::InvalidChange(ChangeError::MissingPath(_))),
            "{err}"
        );
    }
}
