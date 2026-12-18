//! The messages of the protocol.

use graftwood_core::{
    BlobId, Changeset, ChangesetId, GitOid, RefName, RefUpdate, RepoId, RepoPath, Tree, TreeId,
};

use super::error::WireError;
use crate::types::*;

/// A request from a client. Every request names the repository it is about
/// (ADR 0004), except `Ping`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Request {
    /// Check the connection is alive. Answers [`Response::Pong`].
    Ping,

    // -- Reading immutable objects (the `ObjectService` interface) --
    GetChangeset {
        repo: RepoId,
        id: ChangesetId,
    },
    GetRootTree {
        repo: RepoId,
        changeset: ChangesetId,
    },
    GetTree {
        repo: RepoId,
        id: TreeId,
    },
    /// Fetch a blob as its storage frame. The client opens and verifies it.
    GetBlob {
        repo: RepoId,
        id: BlobId,
    },

    // -- Writing --
    /// Upload a blob as a storage frame. The server opens it and checks it is
    /// exactly the blob `id`.
    UploadBlob {
        repo: RepoId,
        id: BlobId,
        frame: Vec<u8>,
    },
    /// Upload many blobs as storage frames, each opened and checked exactly as
    /// for [`UploadBlob`](Self::UploadBlob), and acknowledge once all are
    /// durable, so the server can share the cost of making them so (protocol
    /// version 3).
    UploadBlobs {
        repo: RepoId,
        blobs: Vec<(BlobId, Vec<u8>)>,
    },
    /// Which of these blobs does the server lack?
    MissingBlobs {
        repo: RepoId,
        ids: Vec<BlobId>,
    },
    CreateChangeset {
        repo: RepoId,
        new: NewChangeset,
    },

    // -- Git import mappings (protocol version 4, ADR 0068) --
    /// Which changeset each git commit became.
    ChangesetsForGit {
        repo: RepoId,
        oids: Vec<GitOid>,
    },
    /// Which git commit each changeset came from.
    GitForChangesets {
        repo: RepoId,
        changesets: Vec<ChangesetId>,
    },
    /// Record that an import mapped these git commits to these changesets.
    RecordGitCommits {
        repo: RepoId,
        entries: Vec<(GitOid, ChangesetId)>,
    },
    /// May the caller read every path of the repository? Export asks first,
    /// because the server filters a partial reader's answers (ADR 0075).
    CanReadAll {
        repo: RepoId,
    },

    // -- Refs --
    GetRef {
        repo: RepoId,
        name: RefName,
    },
    ListRefs {
        repo: RepoId,
    },
    MoveRef {
        repo: RepoId,
        name: RefName,
        expected: Option<ChangesetId>,
        new: ChangesetId,
        mode: MoveMode,
    },
    DeleteRef {
        repo: RepoId,
        name: RefName,
        expected: ChangesetId,
    },
    /// Ref updates after `after_seq`. If there are none and `wait_millis` is
    /// not zero, wait up to that long for one.
    RefUpdates {
        repo: RepoId,
        after_seq: u64,
        limit: u64,
        wait_millis: u64,
    },

    // -- Integrating work --
    Land {
        repo: RepoId,
        tip: ChangesetId,
        target: RefName,
    },
    Merge {
        repo: RepoId,
        request: MergeRequest,
    },
    Rebase {
        repo: RepoId,
        id: ChangesetId,
        onto: ChangesetId,
    },
    RebaseStack {
        repo: RepoId,
        tip: ChangesetId,
        onto: ChangesetId,
    },
    Revert {
        repo: RepoId,
        request: RevertRequest,
    },

    // -- Queries --
    History {
        repo: RepoId,
        start: ChangesetId,
        mode: HistoryMode,
        cursor: Option<HistoryCursor>,
        limit: u64,
    },
    DiffChangesets {
        repo: RepoId,
        from: ChangesetId,
        to: ChangesetId,
    },
    DiffAgainstMergeBase {
        repo: RepoId,
        target: ChangesetId,
        tip: ChangesetId,
    },
    MergeBases {
        repo: RepoId,
        a: ChangesetId,
        b: ChangesetId,
    },
    IsAncestor {
        repo: RepoId,
        ancestor: ChangesetId,
        descendant: ChangesetId,
    },
    IsLanded {
        repo: RepoId,
        id: ChangesetId,
    },
    ListUnlanded {
        repo: RepoId,
        after_seq: u64,
        limit: u64,
    },

    // -- Added in protocol version 2 (ADR 0029) --
    /// Changesets on the first-parent line from `start` that touched `path`.
    PathHistory {
        repo: RepoId,
        start: ChangesetId,
        path: RepoPath,
        cursor: Option<PathHistoryCursor>,
        limit: u64,
    },
    /// Line-by-line blame of the file at `path` as of `changeset`.
    Blame {
        repo: RepoId,
        changeset: ChangesetId,
        path: RepoPath,
    },
    /// Where the files `changeset` added were copied or renamed from.
    CopiesIn {
        repo: RepoId,
        changeset: ChangesetId,
    },
    /// Files at `changeset` whose paths match a glob.
    SearchPaths {
        repo: RepoId,
        changeset: ChangesetId,
        pattern: String,
        case_insensitive: bool,
        cursor: Option<SearchCursor>,
        limit: u64,
    },
}

impl Request {
    /// The first protocol version that has this operation.
    pub fn min_version(&self) -> u16 {
        match self.opcode() {
            33.. => 5,
            30..=32 => 4,
            29 => 3,
            25..=28 => 2,
            _ => 1,
        }
    }
}

/// The successful answer to a request. Each request has exactly one kind of
/// answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Response {
    Pong,
    Changeset(Option<Changeset>),
    RootTree(Option<TreeId>),
    Tree(Option<Tree>),
    /// A blob's storage frame, if the server has it.
    Blob(Option<Vec<u8>>),
    Uploaded,
    Missing(Vec<BlobId>),
    Created(CreatedChangeset),
    Ref(Option<ChangesetId>),
    Refs(Vec<(RefName, ChangesetId)>),
    RefMove(RefMove),
    RefUpdates(Vec<RefUpdate>),
    Land(LandOutcome),
    Merge(MergeOutcome),
    Rebase(RebaseOutcome),
    RebaseStack(StackRebase),
    Revert(RevertOutcome),
    History(HistoryPage),
    Diff(Vec<DiffEntry>),
    MergeBaseDiff(MergeBaseDiff),
    Bases(Vec<ChangesetId>),
    Bool(bool),
    Unlanded(UnlandedPage),
    PathHistory(PathHistoryPage),
    Blame(Option<FileBlame>),
    Copies(Vec<CopyRecord>),
    Search(SearchPage),
    /// The changeset for each requested git commit, aligned with the request.
    ChangesetsForGit(Vec<Option<ChangesetId>>),
    /// Every git commit that became each requested changeset, aligned with the request.
    GitForChangesets(Vec<Vec<GitOid>>),
    /// How many mapping entries were newly recorded.
    GitCommitsRecorded(u64),
}

/// What a reply carries: the answer, or the reason there is none.
pub type Reply = Result<Response, WireError>;

/// The first message from the client on a new connection.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClientHello {
    /// Protocol versions the client can speak, any order.
    pub versions: Vec<u16>,
    /// A name for logs, such as `gw 0.1.0`.
    pub client: String,
    /// Opaque credentials for the server's authenticator. Empty for none.
    pub credentials: Vec<u8>,
}

/// The server's answer to a hello.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ServerHello {
    Accepted {
        /// The version chosen: the highest both sides speak.
        version: u16,
        server: String,
        /// The largest frame the server accepts.
        max_frame: u64,
    },
    Rejected(WireError),
}
