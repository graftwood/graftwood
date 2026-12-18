//! One example of every request, reply and error, for tests and fuzzing.
//!
//! The examples are valid, cover every operation (a test checks the numbers
//! 0 to 32 are all there), and use small, fixed values. They are the seed
//! corpus the fuzzer mutates and what the codec tests round-trip.

use graftwood_core::{
    BlobId, Change, Changeset, ChangesetId, FileMode, GitOid, LogEntry, Name, RefName, RefUpdate,
    RepoId, RepoPath, Tree, TreeEntry, TreeId,
};

use super::*;
use crate::types::*;

pub(crate) fn repo() -> RepoId {
    RepoId::new("project").unwrap()
}

pub fn cid(n: u8) -> ChangesetId {
    ChangesetId::from_bytes([n; 32])
}

pub(crate) fn bid(n: u8) -> BlobId {
    BlobId::from_bytes([n; 32])
}

pub fn oid(n: u8) -> GitOid {
    GitOid::from_bytes(&[n; 20]).unwrap()
}

pub fn oid256(n: u8) -> GitOid {
    GitOid::from_bytes(&[n; 32]).unwrap()
}

pub(crate) fn tid(n: u8) -> TreeId {
    TreeId::from_bytes([n; 32])
}

pub(crate) fn name(text: &str) -> RefName {
    RefName::new(text).unwrap()
}

pub(crate) fn file(n: u8, mode: FileMode) -> FileEntry {
    FileEntry { blob: bid(n), mode }
}

pub(crate) fn conflicts() -> Vec<Conflict> {
    vec![
        Conflict {
            path: RepoPath::new("src/lib.rs").unwrap(),
            base: Some(MergeEntry::File(file(1, FileMode::Regular))),
            ours: Some(MergeEntry::File(file(2, FileMode::Executable))),
            theirs: None,
        },
        Conflict {
            path: RepoPath::new("dir").unwrap(),
            base: None,
            ours: Some(MergeEntry::Dir(tid(3))),
            theirs: Some(MergeEntry::File(file(4, FileMode::Symlink))),
        },
    ]
}

pub fn changeset() -> Changeset {
    Changeset::new(
        vec![cid(1), cid(2)],
        vec![
            Change::Upsert {
                path: RepoPath::new("a/b.txt").unwrap(),
                blob: bid(7),
                mode: FileMode::Regular,
            },
            Change::Delete {
                path: RepoPath::new("old").unwrap(),
            },
        ],
        "Ada <ada@example.com>".into(),
        "A message\n\nwith a body".into(),
        1_700_000_000,
    )
    .unwrap()
}

pub fn tree() -> Tree {
    Tree::from_iter([
        (
            Name::new("f").unwrap(),
            TreeEntry::File {
                blob: bid(9),
                mode: FileMode::Regular,
            },
        ),
        (Name::new("d").unwrap(), TreeEntry::Dir(tid(8))),
    ])
}

pub(crate) fn new_changeset() -> NewChangeset {
    NewChangeset {
        parents: vec![cid(1)],
        changes: vec![
            Change::Upsert {
                path: RepoPath::new("x").unwrap(),
                blob: bid(5),
                mode: FileMode::Executable,
            },
            Change::Delete {
                path: RepoPath::new("y/z").unwrap(),
            },
        ],
        author: "agent".into(),
        message: "work".into(),
        timestamp_secs: -5,
    }
}

pub fn requests() -> Vec<Request> {
    let r = repo();
    vec![
        Request::Ping,
        Request::GetChangeset {
            repo: r.clone(),
            id: cid(1),
        },
        Request::GetRootTree {
            repo: r.clone(),
            changeset: cid(2),
        },
        Request::GetTree {
            repo: r.clone(),
            id: tid(3),
        },
        Request::GetBlob {
            repo: r.clone(),
            id: bid(4),
        },
        Request::UploadBlob {
            repo: r.clone(),
            id: bid(5),
            frame: vec![0, 1, 2, 3],
        },
        Request::UploadBlobs {
            repo: r.clone(),
            blobs: vec![(bid(5), vec![0, 1, 2, 3]), (bid(6), vec![9])],
        },
        Request::UploadBlobs {
            repo: r.clone(),
            blobs: vec![],
        },
        Request::MissingBlobs {
            repo: r.clone(),
            ids: vec![bid(1), bid(2), bid(3)],
        },
        Request::MissingBlobs {
            repo: r.clone(),
            ids: vec![],
        },
        Request::CreateChangeset {
            repo: r.clone(),
            new: new_changeset(),
        },
        Request::GetRef {
            repo: r.clone(),
            name: name("main"),
        },
        Request::ListRefs { repo: r.clone() },
        Request::MoveRef {
            repo: r.clone(),
            name: name("release/1.0"),
            expected: Some(cid(1)),
            new: cid(2),
            mode: MoveMode::FastForwardOnly,
        },
        Request::MoveRef {
            repo: r.clone(),
            name: name("main"),
            expected: None,
            new: cid(2),
            mode: MoveMode::Force,
        },
        Request::DeleteRef {
            repo: r.clone(),
            name: name("release/2"),
            expected: cid(9),
        },
        Request::RefUpdates {
            repo: r.clone(),
            after_seq: 300,
            limit: 50,
            wait_millis: 2500,
        },
        Request::Land {
            repo: r.clone(),
            tip: cid(1),
            target: name("main"),
        },
        Request::Merge {
            repo: r.clone(),
            request: MergeRequest {
                ours: cid(1),
                theirs: cid(2),
                author: "m".into(),
                message: "merge".into(),
                timestamp_secs: 42,
            },
        },
        Request::Rebase {
            repo: r.clone(),
            id: cid(1),
            onto: cid(2),
        },
        Request::RebaseStack {
            repo: r.clone(),
            tip: cid(1),
            onto: cid(2),
        },
        Request::Revert {
            repo: r.clone(),
            request: RevertRequest {
                target: cid(1),
                onto: cid(2),
                author: "r".into(),
                message: "revert".into(),
                timestamp_secs: 7,
            },
        },
        Request::History {
            repo: r.clone(),
            start: cid(1),
            mode: HistoryMode::All,
            cursor: Some(HistoryCursor::new(vec![cid(2), cid(3)])),
            limit: 25,
        },
        Request::History {
            repo: r.clone(),
            start: cid(1),
            mode: HistoryMode::FirstParent,
            cursor: None,
            limit: 1,
        },
        Request::DiffChangesets {
            repo: r.clone(),
            from: cid(1),
            to: cid(2),
        },
        Request::DiffAgainstMergeBase {
            repo: r.clone(),
            target: cid(1),
            tip: cid(2),
        },
        Request::MergeBases {
            repo: r.clone(),
            a: cid(1),
            b: cid(2),
        },
        Request::IsAncestor {
            repo: r.clone(),
            ancestor: cid(1),
            descendant: cid(2),
        },
        Request::IsLanded {
            repo: r.clone(),
            id: cid(1),
        },
        Request::ListUnlanded {
            repo: r.clone(),
            after_seq: 10,
            limit: 100,
        },
        Request::PathHistory {
            repo: r.clone(),
            start: cid(1),
            path: RepoPath::new("src/lib.rs").unwrap(),
            cursor: Some(PathHistoryCursor(cid(2))),
            limit: 30,
        },
        Request::PathHistory {
            repo: r.clone(),
            start: cid(1),
            path: RepoPath::new("a").unwrap(),
            cursor: None,
            limit: 1,
        },
        Request::Blame {
            repo: r.clone(),
            changeset: cid(3),
            path: RepoPath::new("a/b.txt").unwrap(),
        },
        Request::CopiesIn {
            repo: r.clone(),
            changeset: cid(4),
        },
        Request::SearchPaths {
            repo: r.clone(),
            changeset: cid(5),
            pattern: "src/**/*.rs".into(),
            case_insensitive: true,
            cursor: Some(SearchCursor(RepoPath::new("src/a").unwrap())),
            limit: 100,
        },
        Request::SearchPaths {
            repo: r.clone(),
            changeset: cid(5),
            pattern: "*".into(),
            case_insensitive: false,
            cursor: None,
            limit: 1,
        },
        Request::ChangesetsForGit {
            repo: r.clone(),
            oids: vec![oid(1), oid256(2)],
        },
        Request::GitForChangesets {
            repo: r.clone(),
            changesets: vec![cid(1), cid(2)],
        },
        Request::RecordGitCommits {
            repo: r.clone(),
            entries: vec![(oid(1), cid(1)), (oid256(2), cid(2))],
        },
        Request::CanReadAll { repo: r },
    ]
}

pub fn responses() -> Vec<Response> {
    let created = CreatedChangeset {
        id: cid(1),
        seq: 12,
        is_new: true,
    };
    vec![
        Response::Pong,
        Response::Changeset(Some(changeset())),
        Response::Changeset(None),
        Response::RootTree(Some(tid(1))),
        Response::RootTree(None),
        Response::Tree(Some(tree())),
        Response::Tree(Some(Tree::new())),
        Response::Tree(None),
        Response::Blob(Some(vec![9; 1000])),
        Response::Blob(Some(vec![])),
        Response::Blob(None),
        Response::Uploaded,
        Response::Missing(vec![bid(1), bid(2)]),
        Response::Created(created),
        Response::Ref(Some(cid(4))),
        Response::Ref(None),
        Response::Refs(vec![(name("main"), cid(1)), (name("release/1"), cid(2))]),
        Response::RefMove(RefMove::Moved { seq: 3 }),
        Response::RefMove(RefMove::Unchanged),
        Response::RefMove(RefMove::Mismatch {
            current: Some(cid(5)),
        }),
        Response::RefMove(RefMove::Mismatch { current: None }),
        Response::RefUpdates(vec![
            RefUpdate {
                seq: 1,
                name: name("main"),
                old: None,
                new: Some(cid(1)),
            },
            RefUpdate {
                seq: 2,
                name: name("main"),
                old: Some(cid(1)),
                new: None,
            },
        ]),
        Response::Land(LandOutcome::Landed {
            tip: cid(1),
            rebased: 2,
            attempts: 3,
        }),
        Response::Land(LandOutcome::AlreadyLanded { head: cid(2) }),
        Response::Land(LandOutcome::Conflicts {
            at: cid(3),
            conflicts: conflicts(),
        }),
        Response::Land(LandOutcome::Contended { attempts: 10 }),
        Response::Merge(MergeOutcome::UpToDate),
        Response::Merge(MergeOutcome::FastForward(cid(1))),
        Response::Merge(MergeOutcome::Merged(created)),
        Response::Merge(MergeOutcome::Conflicts(conflicts())),
        Response::Rebase(RebaseOutcome::AlreadyBased),
        Response::Rebase(RebaseOutcome::AlreadyApplied),
        Response::Rebase(RebaseOutcome::Rebased(created)),
        Response::Rebase(RebaseOutcome::Conflicts(conflicts())),
        Response::RebaseStack(StackRebase::AlreadyIncluded),
        Response::RebaseStack(StackRebase::NothingToApply),
        Response::RebaseStack(StackRebase::Rebased {
            tip: cid(1),
            rebased: 4,
        }),
        Response::RebaseStack(StackRebase::Conflicts {
            at: cid(2),
            conflicts: conflicts(),
        }),
        Response::Revert(RevertOutcome::Reverted(created)),
        Response::Revert(RevertOutcome::NothingToRevert),
        Response::Revert(RevertOutcome::Conflicts(conflicts())),
        Response::History(HistoryPage {
            entries: vec![HistoryEntry {
                id: cid(1),
                changeset: changeset(),
            }],
            next: Some(HistoryCursor::new(vec![cid(2)])),
        }),
        Response::History(HistoryPage {
            entries: vec![],
            next: None,
        }),
        Response::Diff(vec![
            DiffEntry::Added {
                path: RepoPath::new("a").unwrap(),
                new: file(1, FileMode::Regular),
            },
            DiffEntry::Removed {
                path: RepoPath::new("b").unwrap(),
                old: file(2, FileMode::Regular),
            },
            DiffEntry::Modified {
                path: RepoPath::new("c/d").unwrap(),
                old: file(3, FileMode::Regular),
                new: file(4, FileMode::Executable),
            },
        ]),
        Response::MergeBaseDiff(MergeBaseDiff {
            base: Some(cid(1)),
            entries: vec![],
        }),
        Response::MergeBaseDiff(MergeBaseDiff {
            base: None,
            entries: vec![],
        }),
        Response::Bases(vec![cid(1), cid(2)]),
        Response::Bool(true),
        Response::Bool(false),
        Response::Unlanded(UnlandedPage {
            entries: vec![LogEntry { seq: 5, id: cid(1) }],
            scanned_to: 9,
            complete: false,
        }),
        Response::PathHistory(PathHistoryPage {
            entries: vec![PathHistoryEntry {
                id: cid(1),
                changeset: changeset(),
            }],
            next: Some(PathHistoryCursor(cid(2))),
            scanned: 17,
        }),
        Response::PathHistory(PathHistoryPage {
            entries: vec![],
            next: None,
            scanned: 0,
        }),
        Response::Blame(Some(FileBlame::Lines(vec![
            Run {
                origin: cid(1),
                origin_line: 0,
                len: 12,
            },
            Run {
                origin: cid(2),
                origin_line: 7,
                len: 3,
            },
        ]))),
        Response::Blame(Some(FileBlame::Lines(vec![]))),
        Response::Blame(Some(FileBlame::TooLarge)),
        Response::Blame(Some(FileBlame::Binary)),
        Response::Blame(None),
        Response::Copies(vec![
            CopyRecord {
                destination: RepoPath::new("b").unwrap(),
                source: RepoPath::new("a").unwrap(),
                kind: CopyKind::Rename,
                similarity: 80,
            },
            CopyRecord {
                destination: RepoPath::new("c").unwrap(),
                source: RepoPath::new("a").unwrap(),
                kind: CopyKind::Copy,
                similarity: 100,
            },
        ]),
        Response::Copies(vec![]),
        Response::Search(SearchPage {
            files: vec![(
                RepoPath::new("src/a.rs").unwrap(),
                file(1, FileMode::Regular),
            )],
            next: Some(SearchCursor(RepoPath::new("src/b").unwrap())),
            scanned: 40,
        }),
        Response::Search(SearchPage {
            files: vec![],
            next: None,
            scanned: 3,
        }),
        Response::ChangesetsForGit(vec![Some(cid(1)), None]),
        Response::GitForChangesets(vec![vec![oid(1)], vec![]]),
        Response::GitCommitsRecorded(2),
    ]
}

pub fn errors() -> Vec<WireError> {
    vec![
        WireError::new(ErrorCode::Internal, "something broke"),
        WireError::new(ErrorCode::MissingBlob, "blob missing").with_id([7; 32]),
        WireError::new(ErrorCode::Other(99), ""),
        WireError::new(ErrorCode::Unauthorized, "no credentials"),
    ]
}
