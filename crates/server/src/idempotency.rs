//! Idempotency and retries for creating changesets (task 3.3, ADR 0016).
//!
//! Networks drop acknowledgements, and agents and CI jobs retry. The server
//! makes retrying always safe by making a changeset's identity its entire
//! content:
//!
//! - A changeset's ID is the hash of its parents, changes, author, message
//!   and timestamp. Creating a changeset whose ID already exists is a no-op
//!   that returns the existing one with `is_new: false`.
//! - The timestamp comes from the client, never the server's clock, so a
//!   retried request is byte-for-byte the same request and finds the changeset
//!   its first attempt created, even if that attempt's reply was lost.
//! - A request is checked completely before anything is written, and the one
//!   write that matters (appending to the log) is atomic. A request that fails
//!   leaves nothing behind, so a retry starts clean. Blobs uploaded earlier
//!   stay, and are reused.
//! - The order the changes are listed in does not matter.
//!
//! The same holds for changesets the server makes itself (merge, rebase,
//! revert): each is a pure function of its inputs, with the author's own
//! timestamp carried through or supplied by the caller, so repeating the
//! request yields the same changeset.
//!
//! This module has no code of its own: it holds the tests that pin that
//! behaviour down, including against injected storage failures.

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;
    use std::sync::{Arc, Barrier};
    use std::thread;

    use graftwood_core::{Change, ChangesetId, FileMode};
    use graftwood_store::ChangesetLog;

    use crate::testutil::*;
    use crate::{InMemoryServer, NewChangeset, ServerError};

    fn upload<B, M>(server: &crate::Server<B, M>, p: &str, content: &str) -> Change
    where
        B: graftwood_store::BlobStore,
        M: graftwood_store::MetaStore,
    {
        Change::Upsert {
            path: path(p),
            blob: server
                .upload_blob(&repo(), content.as_bytes().to_vec())
                .unwrap(),
            mode: FileMode::Regular,
        }
    }

    fn request(
        parents: &[ChangesetId],
        changes: Vec<Change>,
        message: &str,
        ts: i64,
    ) -> NewChangeset {
        NewChangeset {
            parents: parents.to_vec(),
            changes,
            author: "agent".into(),
            message: message.into(),
            timestamp_secs: ts,
        }
    }

    #[test]
    fn a_retry_finds_the_changeset_its_first_attempt_made() {
        let server = InMemoryServer::in_memory();
        let changes = vec![upload(&server, "a", "1"), upload(&server, "b", "2")];
        let first = server
            .create_changeset(&repo(), request(&[], changes.clone(), "work", 100))
            .unwrap();
        for _ in 0..3 {
            let again = server
                .create_changeset(&repo(), request(&[], changes.clone(), "work", 100))
                .unwrap();
            assert!(!again.is_new);
            assert_eq!((again.id, again.seq), (first.id, first.seq));
        }
    }

    #[test]
    fn the_order_changes_are_listed_in_does_not_matter() {
        let server = InMemoryServer::in_memory();
        let changes = vec![
            upload(&server, "z", "1"),
            upload(&server, "m/n", "2"),
            upload(&server, "a", "3"),
        ];
        let first = server
            .create_changeset(&repo(), request(&[], changes.clone(), "w", 1))
            .unwrap();
        let mut shuffled = changes;
        shuffled.reverse();
        let second = server
            .create_changeset(&repo(), request(&[], shuffled, "w", 1))
            .unwrap();
        assert_eq!(first.id, second.id);
        assert!(!second.is_new);
    }

    #[test]
    fn any_difference_makes_a_different_changeset() {
        let server = InMemoryServer::in_memory();
        let changes = vec![upload(&server, "f", "x")];
        let base = request(&[], changes.clone(), "msg", 1);
        let ids: Vec<ChangesetId> = [
            base.clone(),
            NewChangeset {
                timestamp_secs: 2,
                ..base.clone()
            },
            NewChangeset {
                message: "other".into(),
                ..base.clone()
            },
            NewChangeset {
                author: "someone else".into(),
                ..base.clone()
            },
            NewChangeset {
                changes: vec![upload(&server, "f", "y")],
                ..base
            },
        ]
        .into_iter()
        .map(|r| server.create_changeset(&repo(), r).unwrap().id)
        .collect();
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), ids.len(), "all five are distinct changesets");
    }

    #[test]
    fn concurrent_identical_requests_create_exactly_one_changeset() {
        let server = Arc::new(InMemoryServer::in_memory());
        let changes = vec![upload(&*server, "f", "contended")];
        let barrier = Arc::new(Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let (server, barrier, changes) =
                    (Arc::clone(&server), Arc::clone(&barrier), changes.clone());
                thread::spawn(move || {
                    barrier.wait();
                    server
                        .create_changeset(&repo(), request(&[], changes, "race", 5))
                        .unwrap()
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|c| c.is_new).count(), 1);
        assert!(results.iter().all(|c| c.id == results[0].id && c.seq == 1));
        assert_eq!(server.meta().scan(&repo(), 0, 100).unwrap().len(), 1);
    }

    #[test]
    fn concurrent_different_requests_all_land_with_distinct_sequence_numbers() {
        let server = Arc::new(InMemoryServer::in_memory());
        let root = server
            .create_changeset(
                &repo(),
                request(&[], vec![upload(&*server, "root", "r")], "root", 0),
            )
            .unwrap();
        let handles: Vec<_> = (0..8)
            .map(|t| {
                let (server, parent) = (Arc::clone(&server), root.id);
                thread::spawn(move || {
                    (0..10)
                        .map(|i| {
                            let change =
                                upload(&*server, &format!("t{t}/f{i}"), &format!("{t}-{i}"));
                            server
                                .create_changeset(
                                    &repo(),
                                    request(&[parent], vec![change], &format!("{t} {i}"), 1),
                                )
                                .unwrap()
                                .seq
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        let mut seqs: Vec<u64> = handles
            .into_iter()
            .flat_map(|h| h.join().unwrap())
            .collect();
        seqs.sort();
        assert_eq!(seqs, (2..=81).collect::<Vec<u64>>());
    }

    #[test]
    fn a_lost_acknowledgement_is_recovered_by_retrying() {
        let server = faulty_server();
        let changes = vec![upload(&server, "f", "x")];
        // The append commits, but the caller is told it failed.
        server.meta().fail_append_after.store(1, Ordering::SeqCst);
        let err = server
            .create_changeset(&repo(), request(&[], changes.clone(), "ack lost", 9))
            .unwrap_err();
        assert!(matches!(err, ServerError::Store(_)), "{err}");
        assert_eq!(
            server.meta().scan(&repo(), 0, 10).unwrap().len(),
            1,
            "it did commit"
        );

        // The retry discovers that, and reports the original rather than
        // creating a duplicate.
        let retry = server
            .create_changeset(&repo(), request(&[], changes, "ack lost", 9))
            .unwrap();
        assert!(!retry.is_new);
        assert_eq!(retry.seq, 1);
        assert_eq!(server.meta().scan(&repo(), 0, 10).unwrap().len(), 1);
    }

    #[test]
    fn a_failure_before_the_write_leaves_nothing_and_the_retry_succeeds() {
        let server = faulty_server();
        let changes = vec![upload(&server, "f", "x")];
        server.meta().fail_append_before.store(1, Ordering::SeqCst);
        assert!(
            server
                .create_changeset(&repo(), request(&[], changes.clone(), "x", 1))
                .is_err()
        );
        assert!(server.meta().scan(&repo(), 0, 10).unwrap().is_empty());

        let retry = server
            .create_changeset(&repo(), request(&[], changes, "x", 1))
            .unwrap();
        assert!(retry.is_new);
        assert_eq!(retry.seq, 1);
    }

    #[test]
    fn a_failure_while_building_the_tree_leaves_nothing_and_the_retry_succeeds() {
        let server = faulty_server();
        let changes = vec![upload(&server, "dir/f", "x")];
        server.meta().fail_put_tree.store(1, Ordering::SeqCst);
        assert!(
            server
                .create_changeset(&repo(), request(&[], changes.clone(), "x", 1))
                .is_err()
        );
        assert!(
            server.meta().scan(&repo(), 0, 10).unwrap().is_empty(),
            "no changeset"
        );

        let retry = server
            .create_changeset(&repo(), request(&[], changes, "x", 1))
            .unwrap();
        assert!(retry.is_new);
        assert_eq!(server.files_at(&repo(), &retry.id).unwrap().len(), 1);
    }

    #[test]
    fn repeated_failures_never_leave_a_partial_changeset_behind() {
        let server = faulty_server();
        let changes = vec![upload(&server, "a/b/c", "deep")];
        for _ in 0..5 {
            server.meta().fail_put_tree.store(1, Ordering::SeqCst);
            let _ = server.create_changeset(&repo(), request(&[], changes.clone(), "x", 1));
            server.meta().fail_append_before.store(1, Ordering::SeqCst);
            let _ = server.create_changeset(&repo(), request(&[], changes.clone(), "x", 1));
            assert!(server.meta().scan(&repo(), 0, 10).unwrap().is_empty());
        }
        assert!(
            server
                .create_changeset(&repo(), request(&[], changes, "x", 1))
                .unwrap()
                .is_new
        );
    }

    #[test]
    fn a_request_that_failed_for_a_missing_blob_succeeds_once_the_blob_arrives() {
        let server = InMemoryServer::in_memory();
        let have = upload(&server, "have", "1");
        let late_blob = graftwood_core::BlobId::of(b"arrives later");
        let late = Change::Upsert {
            path: path("late"),
            blob: late_blob,
            mode: FileMode::Regular,
        };
        let req = request(&[], vec![have, late], "needs both", 1);

        assert!(matches!(
            server.create_changeset(&repo(), req.clone()),
            Err(ServerError::MissingBlob(id)) if id == late_blob
        ));
        assert!(server.meta().scan(&repo(), 0, 10).unwrap().is_empty());

        server
            .upload_blob(&repo(), b"arrives later".to_vec())
            .unwrap();
        assert!(server.create_changeset(&repo(), req).unwrap().is_new);
    }

    #[test]
    fn invalid_requests_fail_the_same_way_every_time_without_side_effects() {
        let server = InMemoryServer::in_memory();
        let req = request(&[], vec![delete("never existed")], "bad", 1);
        let first = server
            .create_changeset(&repo(), req.clone())
            .unwrap_err()
            .to_string();
        let second = server
            .create_changeset(&repo(), req)
            .unwrap_err()
            .to_string();
        assert_eq!(first, second);
        assert!(server.meta().scan(&repo(), 0, 10).unwrap().is_empty());
    }
}
