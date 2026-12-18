//! Carrying out wire requests (task 3.19, `docs/wire.md`).
//!
//! [`Server::dispatch`] takes one decoded request, calls the matching
//! operation, and returns the reply to send. It knows nothing about sockets,
//! so the same code serves every transport and is tested without one.
//!
//! Errors are translated for the wire by [`wire_error`]. A client is told what
//! it did wrong, with the ID concerned where there is one. It is not told how
//! the server failed: storage errors become a plain `Internal` and the details
//! stay in the server's log.

use std::time::Duration;

use graftwood_core::integrity::{IntegrityError, open_blob_frame};
use graftwood_core::{BlobId, RepoId};
use graftwood_proto::ObjectService;
use graftwood_proto::wire::{ErrorCode, Reply, Request, Response, WireError};
use graftwood_store::{BlobStore, MetaStore, StoreError};

use crate::{Server, ServerError};

/// Turn a server error into what a client is told.
pub fn wire_error(err: &ServerError) -> WireError {
    let message = err.to_string();
    match err {
        ServerError::Store(StoreError::GitMappingConflict { .. }) => {
            WireError::new(ErrorCode::GitMappingConflict, message)
        }
        ServerError::Store(_) | ServerError::MissingTree(_) | ServerError::Inconsistent(_) => {
            WireError::new(ErrorCode::Internal, "internal error")
        }
        ServerError::IdMismatch { expected, .. } => {
            WireError::new(ErrorCode::IdMismatch, message).with_id(*expected.as_bytes())
        }
        ServerError::BlobTooLarge(_) => WireError::new(ErrorCode::TooLarge, message),
        ServerError::BadFrame(IntegrityError::Mismatch { expected, .. }) => {
            WireError::new(ErrorCode::IdMismatch, message).with_id(*expected)
        }
        ServerError::BadFrame(IntegrityError::TooLarge(_)) => {
            WireError::new(ErrorCode::TooLarge, message)
        }
        ServerError::BadFrame(_) => WireError::new(ErrorCode::BadRequest, message),
        ServerError::InvalidChange(_) => WireError::new(ErrorCode::InvalidChange, message),
        ServerError::InvalidChangeset(_) => WireError::new(ErrorCode::InvalidChangeset, message),
        ServerError::MissingChangeset(id) => {
            WireError::new(ErrorCode::MissingChangeset, message).with_id(*id.as_bytes())
        }
        ServerError::MissingBlob(id) => {
            WireError::new(ErrorCode::MissingBlob, message).with_id(*id.as_bytes())
        }
        ServerError::RefGate { refused: true, .. } => WireError::new(ErrorCode::Forbidden, message),
        ServerError::RefGate { refused: false, .. } => {
            WireError::new(ErrorCode::Unavailable, message)
        }
        ServerError::RefNotAllowed(_) => WireError::new(ErrorCode::RefNotAllowed, message),
        ServerError::RefNotDeletable(_) => WireError::new(ErrorCode::RefNotDeletable, message),
        ServerError::NotFastForward { current, .. } => {
            WireError::new(ErrorCode::NotFastForward, message).with_id(*current.as_bytes())
        }
        ServerError::MultipleMergeBases(_) => {
            WireError::new(ErrorCode::MultipleMergeBases, message)
        }
        ServerError::CannotRebase { id, .. } => {
            WireError::new(ErrorCode::CannotRebase, message).with_id(*id.as_bytes())
        }
        ServerError::BadCursor => WireError::new(ErrorCode::BadCursor, message),
        ServerError::InvalidPattern(_) => WireError::new(ErrorCode::BadRequest, message),
        ServerError::TooMany { .. } | ServerError::TooLong { .. } => {
            WireError::new(ErrorCode::LimitExceeded, message)
        }
    }
}

/// A count from a request, which can be any `u64`, as a `usize`.
fn count(value: u64) -> usize {
    usize::try_from(value).unwrap_or(usize::MAX)
}

impl<B: BlobStore + 'static, M: MetaStore + 'static> graftwood_net::Handler for Server<B, M> {
    fn handle(&self, request: Request) -> Reply {
        self.dispatch(request)
    }
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// A blob's storage frame, checked against its ID before it is returned so
    /// damaged storage is reported and never sent.
    pub fn get_blob_frame(
        &self,
        repo: &RepoId,
        id: &BlobId,
    ) -> Result<Option<Vec<u8>>, ServerError> {
        match self.blobs().get_frame(repo, id)? {
            Some(frame) => {
                open_blob_frame(id, &frame).map_err(|err| {
                    ServerError::Store(graftwood_store::StoreError::Integrity(err))
                })?;
                Ok(Some(frame))
            }
            None => Ok(None),
        }
    }

    /// Carry out a request and return the reply to send.
    pub fn dispatch(&self, request: Request) -> Reply {
        self.try_dispatch(request).map_err(|err| wire_error(&err))
    }

    fn try_dispatch(&self, request: Request) -> Result<Response, ServerError> {
        Ok(match request {
            Request::Ping => Response::Pong,

            Request::GetChangeset { repo, id } => {
                Response::Changeset(self.get_changeset(&repo, &id)?)
            }
            Request::GetRootTree { repo, changeset } => {
                Response::RootTree(self.get_root_tree(&repo, &changeset)?)
            }
            Request::GetTree { repo, id } => Response::Tree(self.get_tree(&repo, &id)?),
            Request::GetBlob { repo, id } => Response::Blob(self.get_blob_frame(&repo, &id)?),

            Request::UploadBlob { repo, id, frame } => {
                self.upload_blob_frame(&repo, &id, &frame)?;
                Response::Uploaded
            }
            Request::UploadBlobs { repo, blobs } => {
                self.upload_blob_frames(&repo, &blobs)?;
                Response::Uploaded
            }
            Request::MissingBlobs { repo, ids } => {
                Response::Missing(self.missing_blobs(&repo, &ids)?)
            }
            Request::CreateChangeset { repo, new } => {
                Response::Created(self.create_changeset(&repo, new)?)
            }

            Request::ChangesetsForGit { repo, oids } => {
                let mut out = Vec::with_capacity(oids.len());
                for oid in oids {
                    out.push(self.meta().changeset_for_git_commit(&repo, &oid)?);
                }
                Response::ChangesetsForGit(out)
            }
            Request::GitForChangesets { repo, changesets } => {
                let mut out = Vec::with_capacity(changesets.len());
                for changeset in changesets {
                    out.push(self.meta().git_commits_for_changeset(&repo, &changeset)?);
                }
                Response::GitForChangesets(out)
            }
            Request::RecordGitCommits { repo, entries } => {
                for (_, changeset) in &entries {
                    if !self.meta().contains(&repo, changeset)? {
                        return Err(ServerError::MissingChangeset(*changeset));
                    }
                }
                let mut recorded = 0u64;
                for (git, changeset) in entries {
                    if self.meta().changeset_for_git_commit(&repo, &git)?.is_none() {
                        recorded += 1;
                    }
                    self.meta().record_git_commit(&repo, git, changeset)?;
                }
                Response::GitCommitsRecorded(recorded)
            }

            // The policy wrapper answers this; without one, every path is readable.
            Request::CanReadAll { .. } => Response::Bool(true),
            Request::GetRef { repo, name } => Response::Ref(self.get_ref(&repo, &name)?),
            Request::ListRefs { repo } => Response::Refs(self.list_refs(&repo)?),
            Request::MoveRef {
                repo,
                name,
                expected,
                new,
                mode,
            } => Response::RefMove(self.move_ref(&repo, &name, expected, new, mode)?),
            Request::DeleteRef {
                repo,
                name,
                expected,
            } => Response::RefMove(self.delete_ref(&repo, &name, expected)?),
            Request::RefUpdates {
                repo,
                after_seq,
                limit,
                wait_millis,
            } => {
                let updates = if wait_millis == 0 {
                    self.ref_updates(&repo, after_seq, count(limit))?
                } else {
                    self.wait_for_ref_updates(
                        &repo,
                        after_seq,
                        count(limit),
                        Duration::from_millis(wait_millis),
                    )?
                };
                Response::RefUpdates(updates)
            }

            Request::Land { repo, tip, target } => Response::Land(self.land(&repo, &tip, &target)?),
            Request::Merge { repo, request } => Response::Merge(self.merge(&repo, request)?),
            Request::Rebase { repo, id, onto } => Response::Rebase(self.rebase(&repo, &id, &onto)?),
            Request::RebaseStack { repo, tip, onto } => {
                Response::RebaseStack(self.rebase_stack(&repo, &tip, &onto)?)
            }
            Request::Revert { repo, request } => Response::Revert(self.revert(&repo, request)?),

            Request::History {
                repo,
                start,
                mode,
                cursor,
                limit,
            } => Response::History(self.history(
                &repo,
                &start,
                mode,
                cursor.as_ref(),
                count(limit),
            )?),
            Request::DiffChangesets { repo, from, to } => {
                Response::Diff(self.diff_changesets(&repo, &from, &to)?)
            }
            Request::DiffAgainstMergeBase { repo, target, tip } => {
                Response::MergeBaseDiff(self.diff_against_merge_base(&repo, &target, &tip)?)
            }
            Request::MergeBases { repo, a, b } => Response::Bases(self.merge_bases(&repo, &a, &b)?),
            Request::IsAncestor {
                repo,
                ancestor,
                descendant,
            } => Response::Bool(self.is_ancestor(&repo, &ancestor, &descendant)?),
            Request::IsLanded { repo, id } => Response::Bool(self.is_landed(&repo, &id)?),
            Request::ListUnlanded {
                repo,
                after_seq,
                limit,
            } => Response::Unlanded(self.list_unlanded(&repo, after_seq, count(limit))?),
            Request::PathHistory {
                repo,
                start,
                path,
                cursor,
                limit,
            } => Response::PathHistory(self.path_history(
                &repo,
                &start,
                &path,
                cursor,
                count(limit),
            )?),
            Request::Blame {
                repo,
                changeset,
                path,
            } => Response::Blame(self.blame(&repo, &changeset, &path)?),
            Request::CopiesIn { repo, changeset } => {
                Response::Copies(self.copies_in(&repo, &changeset)?)
            }
            Request::SearchPaths {
                repo,
                changeset,
                pattern,
                case_insensitive,
                cursor,
                limit,
            } => {
                let compiled = crate::search::PathPattern::new(&pattern, case_insensitive)
                    .map_err(|e| ServerError::InvalidPattern(e.to_string()))?;
                Response::Search(self.search_paths(
                    &repo,
                    &changeset,
                    &compiled,
                    cursor.as_ref(),
                    count(limit),
                )?)
            }
        })
    }
}

#[cfg(test)]
mod tests {
    use graftwood_core::{Change, ChangesetId, FileMode, RefName, RepoPath};
    use graftwood_proto::wire::{decode_reply, encode_reply};
    use graftwood_proto::{
        HistoryMode, LandOutcome, MergeOutcome, MergeRequest, MoveMode, NewChangeset,
        RebaseOutcome, RefMove, RevertOutcome, RevertRequest, StackRebase,
    };

    use super::*;
    use crate::InMemoryServer;
    use crate::testutil::*;

    /// Send a request through the full wire path: encode it, decode it, run
    /// it, encode the reply, decode that. What comes back is what a client sees.
    fn call(server: &InMemoryServer, request: Request) -> Reply {
        let (id, decoded) = Request::decode(&request.encode(77)).unwrap();
        assert_eq!(decoded, request);
        let reply = server.dispatch(decoded);
        let (reply_id, over_the_wire) = decode_reply(&encode_reply(id, &reply)).unwrap();
        assert_eq!(reply_id, 77);
        assert_eq!(over_the_wire, reply);
        over_the_wire
    }

    fn ok(server: &InMemoryServer, request: Request) -> Response {
        match call(server, request) {
            Ok(response) => response,
            Err(err) => panic!("unexpected error: {err}"),
        }
    }

    fn main_ref() -> RefName {
        RefName::new("main").unwrap()
    }

    #[test]
    fn a_full_session_through_the_wire_path() {
        let server = InMemoryServer::in_memory();
        let r = repo();

        assert_eq!(ok(&server, Request::Ping), Response::Pong);

        // Which blobs are missing, then upload them as frames.
        let content = b"hello from the wire".to_vec();
        let blob_id = graftwood_core::BlobId::of(&content);
        let Response::Missing(missing) = ok(
            &server,
            Request::MissingBlobs {
                repo: r.clone(),
                ids: vec![blob_id],
            },
        ) else {
            panic!()
        };
        assert_eq!(missing, [blob_id]);
        let frame = graftwood_core::frame::encode(&content).unwrap();
        assert_eq!(
            ok(
                &server,
                Request::UploadBlob {
                    repo: r.clone(),
                    id: blob_id,
                    frame
                }
            ),
            Response::Uploaded
        );
        let Response::Missing(missing) = ok(
            &server,
            Request::MissingBlobs {
                repo: r.clone(),
                ids: vec![blob_id],
            },
        ) else {
            panic!()
        };
        assert!(missing.is_empty());

        // Create a changeset naming it, and land it.
        let Response::Created(created) = ok(
            &server,
            Request::CreateChangeset {
                repo: r.clone(),
                new: NewChangeset {
                    parents: vec![],
                    changes: vec![Change::Upsert {
                        path: RepoPath::new("greeting.txt").unwrap(),
                        blob: blob_id,
                        mode: FileMode::Regular,
                    }],
                    author: "wire".into(),
                    message: "first".into(),
                    timestamp_secs: 1,
                },
            },
        ) else {
            panic!()
        };
        assert!(created.is_new);
        let Response::Land(LandOutcome::Landed { tip, .. }) = ok(
            &server,
            Request::Land {
                repo: r.clone(),
                tip: created.id,
                target: main_ref(),
            },
        ) else {
            panic!("expected a landing")
        };
        assert_eq!(tip, created.id);
        assert_eq!(
            ok(
                &server,
                Request::GetRef {
                    repo: r.clone(),
                    name: main_ref()
                }
            ),
            Response::Ref(Some(created.id))
        );

        // Read it all back: changeset, root tree, tree, blob frame.
        let Response::Changeset(Some(changeset)) = ok(
            &server,
            Request::GetChangeset {
                repo: r.clone(),
                id: created.id,
            },
        ) else {
            panic!()
        };
        assert_eq!(changeset.message(), "first");
        let Response::RootTree(Some(root)) = ok(
            &server,
            Request::GetRootTree {
                repo: r.clone(),
                changeset: created.id,
            },
        ) else {
            panic!()
        };
        let Response::Tree(Some(tree)) = ok(
            &server,
            Request::GetTree {
                repo: r.clone(),
                id: root,
            },
        ) else {
            panic!()
        };
        assert_eq!(tree.len(), 1);
        let Response::Blob(Some(frame)) = ok(
            &server,
            Request::GetBlob {
                repo: r.clone(),
                id: blob_id,
            },
        ) else {
            panic!()
        };
        assert_eq!(
            open_blob_frame(&blob_id, &frame).unwrap().content(),
            content
        );
        // Absent things are `None`, not errors.
        let ghost = ChangesetId::from_bytes([9; 32]);
        assert_eq!(
            ok(
                &server,
                Request::GetChangeset {
                    repo: r.clone(),
                    id: ghost
                }
            ),
            Response::Changeset(None)
        );
    }

    /// A tiny history built through the API, for the query operations.
    fn history_fixture(server: &InMemoryServer) -> [ChangesetId; 4] {
        let a = make(server, &[], &[("a", "1"), ("shared", "s")], &[], "a");
        let b = make(server, &[a], &[("b", "2")], &[], "b");
        let c = make(server, &[a], &[("c", "3")], &[], "c");
        let d = make(server, &[b], &[("d", "4")], &["a"], "d");
        [a, b, c, d]
    }

    #[test]
    fn queries_return_what_the_server_methods_return() {
        let server = InMemoryServer::in_memory();
        let r = repo();
        let [a, b, c, d] = history_fixture(&server);

        assert_eq!(
            ok(
                &server,
                Request::IsAncestor {
                    repo: r.clone(),
                    ancestor: a,
                    descendant: d
                }
            ),
            Response::Bool(true)
        );
        assert_eq!(
            ok(
                &server,
                Request::IsAncestor {
                    repo: r.clone(),
                    ancestor: c,
                    descendant: d
                }
            ),
            Response::Bool(false)
        );
        assert_eq!(
            ok(
                &server,
                Request::MergeBases {
                    repo: r.clone(),
                    a: c,
                    b: d
                }
            ),
            Response::Bases(vec![a])
        );
        let Response::Diff(entries) = ok(
            &server,
            Request::DiffChangesets {
                repo: r.clone(),
                from: b,
                to: d,
            },
        ) else {
            panic!()
        };
        assert_eq!(entries.len(), 2, "d added a file and removed another");
        let Response::MergeBaseDiff(against) = ok(
            &server,
            Request::DiffAgainstMergeBase {
                repo: r.clone(),
                target: c,
                tip: d,
            },
        ) else {
            panic!()
        };
        assert_eq!(against.base, Some(a));

        // History, paged through a cursor.
        let Response::History(first) = ok(
            &server,
            Request::History {
                repo: r.clone(),
                start: d,
                mode: HistoryMode::FirstParent,
                cursor: None,
                limit: 2,
            },
        ) else {
            panic!()
        };
        assert_eq!(
            first.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
            [d, b]
        );
        let Response::History(rest) = ok(
            &server,
            Request::History {
                repo: r.clone(),
                start: d,
                mode: HistoryMode::FirstParent,
                cursor: first.next,
                limit: 10,
            },
        ) else {
            panic!()
        };
        assert_eq!(rest.entries.iter().map(|e| e.id).collect::<Vec<_>>(), [a]);

        // Nothing is landed yet, so everything is unlanded.
        assert_eq!(
            ok(
                &server,
                Request::IsLanded {
                    repo: r.clone(),
                    id: a
                }
            ),
            Response::Bool(false)
        );
        let Response::Unlanded(page) = ok(
            &server,
            Request::ListUnlanded {
                repo: r,
                after_seq: 0,
                limit: 100,
            },
        ) else {
            panic!()
        };
        assert_eq!(page.entries.len(), 4);
        assert!(page.complete);
    }

    #[test]
    fn integrating_operations_work_through_the_wire() {
        let server = InMemoryServer::in_memory();
        let r = repo();
        let base = make(&server, &[], &[("s", "s")], &[], "base");
        let main = make(&server, &[base], &[("m", "m")], &[], "main moved");
        let work = make(&server, &[base], &[("w", "w")], &[], "work");
        let other = make(&server, &[base], &[("o", "o")], &[], "other");

        let Response::Rebase(RebaseOutcome::Rebased(rebased)) = ok(
            &server,
            Request::Rebase {
                repo: r.clone(),
                id: work,
                onto: main,
            },
        ) else {
            panic!("expected a rebase")
        };
        assert_ne!(rebased.id, work);
        assert!(matches!(
            ok(
                &server,
                Request::RebaseStack {
                    repo: r.clone(),
                    tip: work,
                    onto: main
                }
            ),
            Response::RebaseStack(StackRebase::Rebased { rebased: 1, .. })
        ));
        let merge_request = MergeRequest {
            ours: work,
            theirs: other,
            author: "m".into(),
            message: "merge".into(),
            timestamp_secs: 5,
        };
        assert!(matches!(
            ok(
                &server,
                Request::Merge {
                    repo: r.clone(),
                    request: merge_request
                }
            ),
            Response::Merge(MergeOutcome::Merged(_))
        ));
        let Response::Revert(RevertOutcome::Reverted(undo)) = ok(
            &server,
            Request::Revert {
                repo: r.clone(),
                request: RevertRequest {
                    target: work,
                    onto: work,
                    author: "r".into(),
                    message: "undo".into(),
                    timestamp_secs: 6,
                },
            },
        ) else {
            panic!("expected a revert")
        };
        assert_ne!(undo.id, work);
    }

    #[test]
    fn the_version_two_queries_answer_through_the_wire_path() {
        use graftwood_proto::{CopyKind, FileBlame, PathHistoryCursor};
        let server = InMemoryServer::in_memory();
        let r = repo();
        let text = "one\ntwo\nthree\nfour\nfive\nsix\nseven\n";
        let a = make(
            &server,
            &[],
            &[("src/a.txt", text), ("keep", "k\n")],
            &[],
            "a",
        );
        let b = make(
            &server,
            &[a],
            &[("src/a.txt", &format!("{text}eight\n"))],
            &[],
            "b",
        );
        let c = make(
            &server,
            &[b],
            &[("src/moved.txt", &format!("{text}eight\n"))],
            &["src/a.txt"],
            "c",
        );

        // Path history, paged through a cursor.
        let Response::PathHistory(first) = ok(
            &server,
            Request::PathHistory {
                repo: r.clone(),
                start: b,
                path: path("src/a.txt"),
                cursor: None,
                limit: 1,
            },
        ) else {
            panic!()
        };
        assert_eq!(first.entries.iter().map(|e| e.id).collect::<Vec<_>>(), [b]);
        let Response::PathHistory(rest) = ok(
            &server,
            Request::PathHistory {
                repo: r.clone(),
                start: b,
                path: path("src/a.txt"),
                cursor: first.next,
                limit: 10,
            },
        ) else {
            panic!()
        };
        assert_eq!(rest.entries.iter().map(|e| e.id).collect::<Vec<_>>(), [a]);
        assert_eq!(rest.next, None::<PathHistoryCursor>);

        // Blame.
        let Response::Blame(Some(FileBlame::Lines(runs))) = ok(
            &server,
            Request::Blame {
                repo: r.clone(),
                changeset: b,
                path: path("src/a.txt"),
            },
        ) else {
            panic!()
        };
        assert_eq!(
            runs.iter().map(|x| (x.origin, x.len)).collect::<Vec<_>>(),
            [(a, 7), (b, 1)]
        );
        assert_eq!(
            ok(
                &server,
                Request::Blame {
                    repo: r.clone(),
                    changeset: b,
                    path: path("nope")
                }
            ),
            Response::Blame(None)
        );

        // Copies.
        let Response::Copies(records) = ok(
            &server,
            Request::CopiesIn {
                repo: r.clone(),
                changeset: c,
            },
        ) else {
            panic!()
        };
        assert_eq!(records.len(), 1);
        assert_eq!(
            (records[0].kind, records[0].source.as_str()),
            (CopyKind::Rename, "src/a.txt")
        );

        // Search, paged, and with a bad pattern.
        let Response::Search(found) = ok(
            &server,
            Request::SearchPaths {
                repo: r.clone(),
                changeset: b,
                pattern: "*.txt".into(),
                case_insensitive: false,
                cursor: None,
                limit: 10,
            },
        ) else {
            panic!()
        };
        assert_eq!(found.files.len(), 1);
        let err = call(
            &server,
            Request::SearchPaths {
                repo: r,
                changeset: b,
                pattern: "a//b".into(),
                case_insensitive: false,
                cursor: None,
                limit: 10,
            },
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::BadRequest);
    }

    #[test]
    fn ref_operations_and_the_update_log() {
        let server = InMemoryServer::in_memory();
        let r = repo();
        let [a, b, ..] = history_fixture(&server);
        let rel = RefName::new("release/1.0").unwrap();

        assert_eq!(
            ok(
                &server,
                Request::MoveRef {
                    repo: r.clone(),
                    name: main_ref(),
                    expected: None,
                    new: a,
                    mode: MoveMode::FastForwardOnly
                }
            ),
            Response::RefMove(RefMove::Moved { seq: 1 })
        );
        assert_eq!(
            ok(
                &server,
                Request::MoveRef {
                    repo: r.clone(),
                    name: rel.clone(),
                    expected: None,
                    new: a,
                    mode: MoveMode::FastForwardOnly
                }
            ),
            Response::RefMove(RefMove::Moved { seq: 2 })
        );
        // A lost race is an answer, not an error.
        assert_eq!(
            ok(
                &server,
                Request::MoveRef {
                    repo: r.clone(),
                    name: main_ref(),
                    expected: None,
                    new: b,
                    mode: MoveMode::FastForwardOnly
                }
            ),
            Response::RefMove(RefMove::Mismatch { current: Some(a) })
        );
        let Response::Refs(refs) = ok(&server, Request::ListRefs { repo: r.clone() }) else {
            panic!()
        };
        assert_eq!(refs, [(main_ref(), a), (rel.clone(), a)]);
        assert_eq!(
            ok(
                &server,
                Request::DeleteRef {
                    repo: r.clone(),
                    name: rel,
                    expected: a
                }
            ),
            Response::RefMove(RefMove::Moved { seq: 3 })
        );

        let Response::RefUpdates(updates) = ok(
            &server,
            Request::RefUpdates {
                repo: r.clone(),
                after_seq: 0,
                limit: 100,
                wait_millis: 0,
            },
        ) else {
            panic!()
        };
        assert_eq!(updates.len(), 3);
        // Waiting with nothing new returns empty after the wait.
        let started = std::time::Instant::now();
        let Response::RefUpdates(none) = ok(
            &server,
            Request::RefUpdates {
                repo: r,
                after_seq: 3,
                limit: 10,
                wait_millis: 150,
            },
        ) else {
            panic!()
        };
        assert!(none.is_empty());
        assert!(started.elapsed() >= Duration::from_millis(150));
    }

    #[test]
    fn errors_carry_a_code_a_message_and_the_id_concerned() {
        let server = InMemoryServer::in_memory();
        let r = repo();
        let ghost = ChangesetId::from_bytes([4; 32]);
        let missing_blob = graftwood_core::BlobId::of(b"never uploaded");

        let err = call(
            &server,
            Request::Land {
                repo: r.clone(),
                tip: ghost,
                target: main_ref(),
            },
        )
        .unwrap_err();
        assert_eq!(
            (err.code, err.id),
            (ErrorCode::MissingChangeset, Some(*ghost.as_bytes()))
        );

        let err = call(
            &server,
            Request::CreateChangeset {
                repo: r.clone(),
                new: NewChangeset {
                    parents: vec![],
                    changes: vec![Change::Upsert {
                        path: RepoPath::new("f").unwrap(),
                        blob: missing_blob,
                        mode: FileMode::Regular,
                    }],
                    author: "a".into(),
                    message: "m".into(),
                    timestamp_secs: 0,
                },
            },
        )
        .unwrap_err();
        assert_eq!(
            (err.code, err.id),
            (ErrorCode::MissingBlob, Some(*missing_blob.as_bytes()))
        );

        let err = call(
            &server,
            Request::MoveRef {
                repo: r.clone(),
                name: RefName::new("dev").unwrap(),
                expected: None,
                new: make(&server, &[], &[("f", "1")], &[], "c"),
                mode: MoveMode::Force,
            },
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::RefNotAllowed);

        // A frame that is not the blob it claims.
        let frame = graftwood_core::frame::encode(b"some other content").unwrap();
        let err = call(
            &server,
            Request::UploadBlob {
                repo: r.clone(),
                id: missing_blob,
                frame,
            },
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::IdMismatch);
        let err = call(
            &server,
            Request::UploadBlob {
                repo: r.clone(),
                id: missing_blob,
                frame: vec![9, 9],
            },
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::BadRequest);

        let err = call(
            &server,
            Request::History {
                repo: r,
                start: make(&server, &[], &[("g", "2")], &[], "h"),
                mode: HistoryMode::FirstParent,
                cursor: Some(graftwood_proto::HistoryCursor::new(vec![ghost, ghost])),
                limit: 5,
            },
        )
        .unwrap_err();
        assert_eq!(err.code, ErrorCode::BadCursor);
    }

    #[test]
    fn storage_failures_are_reported_without_their_details() {
        let err = wire_error(&ServerError::Store(
            graftwood_store::StoreError::backend_msg("/var/lib/graftwood/meta.db: disk I/O error"),
        ));
        assert_eq!(err.code, ErrorCode::Internal);
        assert_eq!(err.message, "internal error");
        assert!(!err.message.contains("/var"));
    }

    #[test]
    fn every_server_error_maps_to_a_code() {
        let id = ChangesetId::from_bytes([1; 32]);
        let blob = graftwood_core::BlobId::from_bytes([2; 32]);
        let name = RefName::new("main").unwrap();
        let cases: Vec<(ServerError, ErrorCode)> = vec![
            (
                ServerError::IdMismatch {
                    expected: blob,
                    actual: blob,
                },
                ErrorCode::IdMismatch,
            ),
            (ServerError::MissingBlob(blob), ErrorCode::MissingBlob),
            (
                ServerError::MissingChangeset(id),
                ErrorCode::MissingChangeset,
            ),
            (
                ServerError::RefNotAllowed(name.clone()),
                ErrorCode::RefNotAllowed,
            ),
            (
                ServerError::RefNotDeletable(name),
                ErrorCode::RefNotDeletable,
            ),
            (
                ServerError::NotFastForward {
                    current: id,
                    new: id,
                },
                ErrorCode::NotFastForward,
            ),
            (
                ServerError::MultipleMergeBases(vec![id, id]),
                ErrorCode::MultipleMergeBases,
            ),
            (
                ServerError::CannotRebase { id, reason: "x" },
                ErrorCode::CannotRebase,
            ),
            (ServerError::BadCursor, ErrorCode::BadCursor),
            (
                ServerError::InvalidPattern("x".into()),
                ErrorCode::BadRequest,
            ),
            (
                ServerError::TooMany {
                    what: "x",
                    limit: 1,
                    got: 2,
                },
                ErrorCode::LimitExceeded,
            ),
            (
                ServerError::TooLong {
                    what: "x",
                    limit: 1,
                    got: 2,
                },
                ErrorCode::LimitExceeded,
            ),
            (
                ServerError::MissingTree(graftwood_core::TreeId::from_bytes([3; 32])),
                ErrorCode::Internal,
            ),
        ];
        for (error, code) in cases {
            assert_eq!(wire_error(&error).code, code, "{error}");
        }
    }

    #[test]
    fn huge_numbers_in_requests_do_not_panic_or_hang() {
        let server = InMemoryServer::in_memory();
        let a = make(&server, &[], &[("f", "1")], &[], "a");
        let r = repo();
        // A limit of u64::MAX is clamped, and an enormous wait is capped.
        assert!(
            call(
                &server,
                Request::History {
                    repo: r.clone(),
                    start: a,
                    mode: HistoryMode::All,
                    cursor: None,
                    limit: u64::MAX
                }
            )
            .is_ok()
        );
        assert!(
            call(
                &server,
                Request::ListUnlanded {
                    repo: r.clone(),
                    after_seq: u64::MAX,
                    limit: u64::MAX
                }
            )
            .is_ok()
        );
        assert!(
            call(
                &server,
                Request::RefUpdates {
                    repo: r,
                    after_seq: u64::MAX,
                    limit: u64::MAX,
                    wait_millis: 0
                }
            )
            .is_ok()
        );
    }

    #[test]
    fn a_damaged_blob_is_an_error_not_bytes_on_the_wire() {
        let fresh = InMemoryServer::in_memory();
        let id = graftwood_core::BlobId::of(b"the real content");
        let impostor = graftwood_core::frame::encode(b"an impostor").unwrap();
        graftwood_store::BlobStore::put_frame(fresh.blobs(), &repo(), &id, &impostor).unwrap();
        let err = call(&fresh, Request::GetBlob { repo: repo(), id }).unwrap_err();
        assert_eq!(err.code, ErrorCode::Internal);
    }
}
