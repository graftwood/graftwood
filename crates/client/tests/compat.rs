//! Every supported protocol version works against the current server, and an
//! operation a version lacks is refused cleanly, not mangled (task 7.8,
//! ADR 0052).

mod common;

use std::sync::Arc;

use common::TestServer;
use graftwood_client::{ClientError, ErrorCode, Options};
use graftwood_core::{BlobId, ChangesetId, GitOid, RefName, RepoId, RepoPath, TreeId};
use graftwood_proto::wire::{Request, SUPPORTED_VERSIONS};
use graftwood_proto::{HistoryMode, MergeRequest, MoveMode, NewChangeset, RevertRequest};
use graftwood_server::net::AllowAll;

fn repo() -> RepoId {
    RepoId::new("compat").unwrap()
}

/// One request of every kind, naming things that do not exist, so what is
/// being checked is that each is understood, not what it does.
fn one_of_each() -> Vec<Request> {
    let r = repo();
    let (c, c2) = (
        ChangesetId::from_bytes([1; 32]),
        ChangesetId::from_bytes([2; 32]),
    );
    let main = RefName::new("main").unwrap();
    let path = RepoPath::new("a/b.txt").unwrap();
    vec![
        Request::Ping,
        Request::GetChangeset {
            repo: r.clone(),
            id: c,
        },
        Request::GetRootTree {
            repo: r.clone(),
            changeset: c,
        },
        Request::GetTree {
            repo: r.clone(),
            id: TreeId::from_bytes([3; 32]),
        },
        Request::GetBlob {
            repo: r.clone(),
            id: BlobId::from_bytes([4; 32]),
        },
        Request::UploadBlob {
            repo: r.clone(),
            id: graftwood_core::Blob::new(b"x".to_vec()).unwrap().id(),
            frame: graftwood_core::frame::encode(b"x").unwrap(),
        },
        Request::UploadBlobs {
            repo: r.clone(),
            blobs: vec![(
                graftwood_core::Blob::new(b"y".to_vec()).unwrap().id(),
                graftwood_core::frame::encode(b"y").unwrap(),
            )],
        },
        Request::MissingBlobs {
            repo: r.clone(),
            ids: vec![BlobId::from_bytes([4; 32])],
        },
        Request::CreateChangeset {
            repo: r.clone(),
            new: NewChangeset {
                parents: vec![c],
                changes: vec![],
                author: "a".into(),
                message: "m".into(),
                timestamp_secs: 1,
            },
        },
        Request::GetRef {
            repo: r.clone(),
            name: main.clone(),
        },
        Request::ListRefs { repo: r.clone() },
        Request::MoveRef {
            repo: r.clone(),
            name: main.clone(),
            expected: None,
            new: c,
            mode: MoveMode::FastForwardOnly,
        },
        Request::DeleteRef {
            repo: r.clone(),
            name: RefName::new("release/1").unwrap(),
            expected: c,
        },
        Request::RefUpdates {
            repo: r.clone(),
            after_seq: 0,
            limit: 10,
            wait_millis: 0,
        },
        Request::Land {
            repo: r.clone(),
            tip: c,
            target: main.clone(),
        },
        Request::Merge {
            repo: r.clone(),
            request: MergeRequest {
                ours: c,
                theirs: c2,
                author: "a".into(),
                message: "m".into(),
                timestamp_secs: 1,
            },
        },
        Request::Rebase {
            repo: r.clone(),
            id: c,
            onto: c2,
        },
        Request::RebaseStack {
            repo: r.clone(),
            tip: c,
            onto: c2,
        },
        Request::Revert {
            repo: r.clone(),
            request: RevertRequest {
                target: c,
                onto: c2,
                author: "a".into(),
                message: "m".into(),
                timestamp_secs: 1,
            },
        },
        Request::History {
            repo: r.clone(),
            start: c,
            mode: HistoryMode::FirstParent,
            cursor: None,
            limit: 10,
        },
        Request::DiffChangesets {
            repo: r.clone(),
            from: c,
            to: c2,
        },
        Request::DiffAgainstMergeBase {
            repo: r.clone(),
            target: c,
            tip: c2,
        },
        Request::MergeBases {
            repo: r.clone(),
            a: c,
            b: c2,
        },
        Request::IsAncestor {
            repo: r.clone(),
            ancestor: c,
            descendant: c2,
        },
        Request::IsLanded {
            repo: r.clone(),
            id: c,
        },
        Request::ListUnlanded {
            repo: r.clone(),
            after_seq: 0,
            limit: 10,
        },
        Request::PathHistory {
            repo: r.clone(),
            start: c,
            path: path.clone(),
            cursor: None,
            limit: 10,
        },
        Request::Blame {
            repo: r.clone(),
            changeset: c,
            path,
        },
        Request::CopiesIn {
            repo: r.clone(),
            changeset: c,
        },
        Request::SearchPaths {
            repo: r.clone(),
            changeset: c,
            pattern: "**".into(),
            case_insensitive: false,
            cursor: None,
            limit: 10,
        },
        Request::ChangesetsForGit {
            repo: r.clone(),
            oids: vec![GitOid::from_bytes(&[5; 20]).unwrap()],
        },
        Request::GitForChangesets {
            repo: r.clone(),
            changesets: vec![c],
        },
        Request::RecordGitCommits {
            repo: r.clone(),
            entries: vec![(GitOid::from_bytes(&[5; 20]).unwrap(), c)],
        },
        Request::CanReadAll { repo: r },
    ]
}

#[test]
fn every_operation_of_every_supported_version_works_and_the_others_are_refused_cleanly() {
    let server = TestServer::start(Arc::new(AllowAll));
    let all = one_of_each();
    let opcodes: std::collections::BTreeSet<u8> = all.iter().map(Request::opcode).collect();
    assert_eq!(opcodes.len(), 34, "one of each operation");

    for &version in SUPPORTED_VERSIONS {
        let mut client = server
            .tcp(&Options {
                max_version: Some(version),
                ..Options::default()
            })
            .unwrap();
        assert_eq!(client.version, version, "the highest both sides speak");
        for request in &all {
            let op = request.opcode();
            let result = client.call(request.clone());
            if request.min_version() <= version {
                // Understood: anything but "bad request" is an ordinary answer
                // (most of these name things that do not exist).
                if let Err(ClientError::Server(e)) = &result {
                    assert_ne!(
                        e.code,
                        ErrorCode::BadRequest,
                        "v{version} op {op}: {}",
                        e.message
                    );
                    assert_ne!(
                        e.code,
                        ErrorCode::Internal,
                        "v{version} op {op}: {}",
                        e.message
                    );
                }
            } else {
                match result {
                    Err(ClientError::Server(e)) => {
                        assert_eq!(e.code, ErrorCode::BadRequest, "v{version} op {op}");
                        assert!(
                            e.message.contains("needs protocol version"),
                            "{}",
                            e.message
                        );
                    }
                    other => panic!("v{version} op {op} should be refused: {other:?}"),
                }
            }
        }
        // Refusing did not break the connection.
        client.ping().unwrap();
    }
}

#[test]
fn a_client_pinned_below_what_the_server_has_still_gets_version_one_semantics() {
    let server = TestServer::start(Arc::new(AllowAll));
    let mut old = server
        .tcp(&Options {
            max_version: Some(1),
            ..Options::default()
        })
        .unwrap();
    // The typed method that needs version 2 refuses before sending anything.
    let err = old
        .blame(
            &repo(),
            &ChangesetId::from_bytes([1; 32]),
            &RepoPath::new("a").unwrap(),
        )
        .unwrap_err();
    assert!(
        err.to_string().contains("needs protocol version 2"),
        "{err}"
    );
    // A client that offers no version the server speaks is turned away, and told what does.
    let hello_versions = Options {
        max_version: Some(0),
        ..Options::default()
    };
    let err = server.tcp(&hello_versions).err().unwrap();
    assert_eq!(err.code(), Some(ErrorCode::UnsupportedVersion));
}
