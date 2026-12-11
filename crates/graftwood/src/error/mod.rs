//! Crate-wide error and result types for the client.

use std::path::PathBuf;

use graftwood_core::{ObjectId, PROTOCOL_VERSION, RepoPath};

/// Errors returned by `gw`.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum Error {
    /// The server could not be reached, or answered with an error status and
    /// no error body.
    #[error("request to {url} failed: {message}")]
    Request {
        /// The URL that was requested.
        url: String,
        /// What went wrong, as reported by the HTTP client.
        message: String,
    },
    /// The server answered, but not with the payload the protocol defines.
    #[error("unexpected response from {url}: {message}")]
    Decode {
        /// The URL that was requested.
        url: String,
        /// Why the body could not be decoded.
        message: String,
    },
    /// The server speaks a protocol version this client cannot bind to.
    #[error(
        "server speaks protocol {}.{}, which this client ({}.{}) cannot use",
        server.0, server.1, PROTOCOL_VERSION.0, PROTOCOL_VERSION.1
    )]
    IncompatibleProtocol {
        /// The server's protocol version.
        server: (u32, u32),
    },
    /// The server rejected a request and said why.
    #[error("{url} answered {status} {code}: {message}")]
    Server {
        /// The URL that was requested.
        url: String,
        /// The HTTP status.
        status: u16,
        /// The error code, such as `RefConflict`.
        code: String,
        /// The server's explanation.
        message: String,
        /// On `Unavailable`: `Some(false)` when the tier refused the request
        /// before running or forwarding it, so a write may be repeated.
        processed: Option<bool>,
    },
    /// An `http://` URL names a host that is not this machine, so the request
    /// would cross a network in plain text. Pass `--allow-insecure-http` to send
    /// it anyway.
    #[error(
        "{url} is plain http to a host that is not this machine; use https, or pass --allow-insecure-http"
    )]
    InsecureUrl {
        /// The URL.
        url: String,
    },
    /// The file named by `--ca-file` cannot be read or holds no certificate.
    #[error("cannot use CA file {}: {message}", path.display())]
    BadCaFile {
        /// The file.
        path: PathBuf,
        /// Why not.
        message: String,
    },
    /// The credentials file cannot be used: other users can read it, or it does not parse or
    /// cannot be written. No token was sent.
    #[error("credentials file {}: {message}", path.display())]
    Credentials {
        /// The file.
        path: PathBuf,
        /// What is wrong.
        message: String,
    },
    /// A remote URL cannot be used: it is not a server address, or it carries a secret.
    #[error("{url} cannot be the remote: {reason}")]
    BadRemote {
        /// The URL.
        url: String,
        /// What is wrong with it.
        reason: String,
    },
    /// The working copy's base changeset is not on the server its remote names, which is
    /// a different repository from the one it was made from. Nothing was written or sent
    /// but the question.
    #[error(
        "{remote} does not hold this working copy's history (its base {base} is unknown there); it was made from {recorded}"
    )]
    WrongRepository {
        /// The server asked now.
        remote: String,
        /// The server the working copy was made from.
        recorded: String,
        /// The base changeset the server does not know.
        base: String,
    },
    /// A rebase, revert, or land conflicts with what the target changed. The
    /// server created nothing and moved nothing; `paths` lists every
    /// conflicting path.
    #[error("{url} answered 409 MergeConflict: {}", conflict_summary(.paths))]
    MergeConflict {
        /// The URL that was requested.
        url: String,
        /// The conflicting paths, in path order.
        paths: Vec<RepoPath>,
    },
    /// `gw update` found local changes where the ref's changes would write.
    /// Nothing was written; commit or revert the paths, then update again.
    #[error(
        "cannot update: local changes collide with the ref's changes; {}",
        conflict_summary(.paths)
    )]
    UpdateConflict {
        /// The paths the ref changed that also have local changes, in path
        /// order. A local file and a ref directory of the same name collide
        /// too.
        paths: Vec<RepoPath>,
    },
    /// `gw commit` created its changeset, but landing it conflicts with what
    /// other writers changed. Nothing was moved and the working copy is
    /// untouched; the changeset stays in the log, unreferenced, so it can be
    /// landed once the conflict is resolved.
    #[error(
        "cannot land {changeset}: {}; the changeset stays in the log, unreferenced",
        conflict_summary(.paths)
    )]
    CommitConflict {
        /// The changeset the commit created.
        changeset: ObjectId,
        /// The conflicting paths, in path order.
        paths: Vec<RepoPath>,
    },
    /// The engine rejected local data: a bad path, or an object whose bytes
    /// do not match its id.
    #[error(transparent)]
    Engine(#[from] graftwood_core::Error),
    /// A file in the working copy could not be read or written.
    #[error("{}: {source}", path.display())]
    Io {
        /// The file or directory involved.
        path: PathBuf,
        /// The underlying failure.
        #[source]
        source: std::io::Error,
    },
    /// A file name in the working copy is not UTF-8.
    #[error("{} is not a UTF-8 path", .0.display())]
    NonUtf8Path(PathBuf),
    /// A checkout would write or remove a path it must not touch: through a
    /// symlinked directory, which could reach outside the working copy, or in
    /// the working copy's own state directory. Paths come from the server, so
    /// this is how `gw` keeps a repository's contents inside the working copy.
    #[error("refusing to write {path}: {reason}")]
    UnsafePath {
        /// The path in the repository.
        path: String,
        /// Why it is refused.
        reason: &'static str,
    },
    /// A checkout holds two paths that the filesystem cannot keep apart, because
    /// it ignores case: writing both would leave one, and `gw commit` would
    /// then record the other as deleted. Nothing was written.
    #[error(
        "{first} and {second} name the same file on this filesystem, which ignores case, \
         so they cannot both be checked out"
    )]
    PathCollision {
        /// The path that was there first.
        first: String,
        /// The path that collides with it.
        second: String,
    },
    /// The directory is not a `gw` working copy.
    #[error("{} is not a gw working copy (no .gw/state)", .0.display())]
    NotAWorkingCopy(PathBuf),
    /// The directory is already a `gw` working copy, or is not empty.
    #[error("{} already holds a working copy or other files", .0.display())]
    AlreadyExists(PathBuf),
    /// The working copy's state file is not valid.
    #[error("{}: corrupt working-copy state: {message}", path.display())]
    BadState {
        /// The state file.
        path: PathBuf,
        /// Why it could not be read.
        message: String,
    },
    /// `gw restore` was given a path that names no tracked file and no local file.
    #[error("nothing to restore at {path}: it is not tracked and not a local file")]
    NothingToRestore {
        /// The path.
        path: String,
    },
    /// A `--meta` argument or a `GRAFTWOOD_AGENT_*` value cannot be recorded as agent context.
    #[error("cannot record {arg} as agent context: {reason}")]
    BadMetadata {
        /// The argument or variable.
        arg: String,
        /// What is wrong with it.
        reason: String,
    },
    /// `--json` was given to a command that has no JSON form. Nothing was done.
    #[error("--json is not supported by `gw {command}`")]
    JsonUnsupported {
        /// The command.
        command: &'static str,
    },
    /// `gw commit` found no changes.
    #[error("nothing to commit")]
    NothingToCommit,
    /// Writing command output failed.
    #[error("cannot write output: {0}")]
    Output(#[source] std::io::Error),
    /// Running `git` to read a repository failed: it is not installed, the
    /// path is not a repository, a name did not resolve, or it stopped
    /// answering.
    #[error("git {command} failed: {message}")]
    GitFailed {
        /// The `git` arguments that were run, without `-C <repo>`.
        command: String,
        /// What `git` or the operating system reported.
        message: String,
    },
    /// An object read from git is not what its kind requires.
    #[error("git object {id} is malformed: {message}")]
    BadGitObject {
        /// The object's id, in hex.
        id: String,
        /// What is wrong with it.
        message: String,
    },
    /// A git commit changes more files than one changeset can hold, so it
    /// cannot be imported as one changeset. Nothing of it was written.
    #[error("git commit {commit} changes {count} files, more than the {limit} one changeset holds")]
    TooManyChanges {
        /// The commit's id, in hex.
        commit: String,
        /// How many files it changes.
        count: usize,
        /// The most a changeset holds.
        limit: usize,
    },
    /// The ref a git import writes holds a changeset the import did not
    /// create (someone landed a native change on it), so the import will not
    /// guess where to continue. Nothing was written.
    #[error("ref {ref_name} points at {tip}, which was not imported from git")]
    NotAnImportRef {
        /// The ref's name.
        ref_name: String,
        /// The changeset it points at.
        tip: ObjectId,
    },
    /// The git commit the ref's last import recorded is no longer on the
    /// branch's first-parent line: the branch was rewritten. Nothing was
    /// written; import into a fresh ref to start over.
    #[error("the ref's last imported commit {recorded} is not on the first-parent line of {tip}")]
    Diverged {
        /// The commit the ref's tip records, in hex.
        recorded: String,
        /// The branch's tip commit, in hex.
        tip: String,
    },
    /// A git import must create a root changeset, and a repository holds only
    /// one, which it already has (or an earlier import was killed before it
    /// recorded its first changeset). Nothing was written; import into an
    /// empty repository.
    #[error("the repository already has a root changeset, so a git import cannot create one")]
    RepositoryNotEmpty,
    /// `--strict` was given and the import or export would leave something
    /// out. Nothing was written.
    #[error("--strict was given and entries would be left out ({count})")]
    SkipsRefused {
        /// How many entries would be left out.
        count: usize,
    },
    /// A git import or export kept losing the race for its ref or branch to
    /// others, and gave up. Run it again; what it created is unreferenced:
    /// changesets in the log, or objects in the repository.
    #[error("ref {ref_name} kept moving while it was being updated")]
    RefRaced {
        /// The ref's name.
        ref_name: String,
    },
    /// The Graftwood ref a git export was asked to follow does not exist.
    #[error("ref {ref_name} does not exist")]
    ExportRefMissing {
        /// The ref's name.
        ref_name: String,
    },
    /// The git branch an export would extend is not a branch it wrote, or
    /// the ref it follows no longer contains what it wrote. Nothing was
    /// written; export to another branch to start over.
    #[error("branch {branch} is at commit {commit}, which {reason}")]
    ExportDiverged {
        /// The git branch, as `refs/heads/...`.
        branch: String,
        /// The branch's tip commit, in hex.
        commit: String,
        /// Why export cannot continue from it.
        reason: String,
    },
    /// `gw skill print` was asked for a file the skill does not have.
    #[error("the skill has no file {name}; it has: {available}")]
    SkillFileNotFound {
        /// The name asked for.
        name: String,
        /// The names the skill has, separated by commas.
        available: String,
    },
    /// `gw skill install` would overwrite a skill directory that differs from
    /// the embedded one. Nothing was written; `--force` overwrites.
    #[error("{} differs from the skill in this gw; pass --force to overwrite it", .path.display())]
    SkillExists {
        /// The first file that differs.
        path: PathBuf,
    },
    /// A line of an `--author-map` file is not a rule.
    #[error("author map line {line}: {message}")]
    BadAuthorMap {
        /// The line's number, from 1.
        line: usize,
        /// What is wrong with it.
        message: String,
    },
}

impl Error {
    /// The stable name of this error, as the agent skill teaches it and as `gw --json`
    /// prints it: the variant's name, the server's own code for an error the server
    /// returned (such as `NotFound`), or the engine's for a local data error.
    #[must_use]
    pub fn code(&self) -> &str {
        match self {
            Self::Server { code, .. } => code,
            Self::Engine(error) => error.code(),
            Self::Request { .. } => "Request",
            Self::Decode { .. } => "Decode",
            Self::IncompatibleProtocol { .. } => "IncompatibleProtocol",
            Self::InsecureUrl { .. } => "InsecureUrl",
            Self::BadCaFile { .. } => "BadCaFile",
            Self::BadRemote { .. } => "BadRemote",
            Self::Credentials { .. } => "Credentials",
            Self::BadMetadata { .. } => "BadMetadata",
            Self::WrongRepository { .. } => "WrongRepository",
            Self::MergeConflict { .. } => "MergeConflict",
            Self::UpdateConflict { .. } => "UpdateConflict",
            Self::CommitConflict { .. } => "CommitConflict",
            Self::Io { .. } => "Io",
            Self::UnsafePath { .. } => "UnsafePath",
            Self::PathCollision { .. } => "PathCollision",
            Self::NotAWorkingCopy(_) => "NotAWorkingCopy",
            Self::NonUtf8Path(_) => "NonUtf8Path",
            Self::AlreadyExists(_) => "AlreadyExists",
            Self::BadState { .. } => "BadState",
            Self::NothingToRestore { .. } => "NothingToRestore",
            Self::NothingToCommit => "NothingToCommit",
            Self::Output(_) => "Output",
            Self::GitFailed { .. } => "GitFailed",
            Self::BadGitObject { .. } => "BadGitObject",
            Self::TooManyChanges { .. } => "TooManyChanges",
            Self::NotAnImportRef { .. } => "NotAnImportRef",
            Self::Diverged { .. } => "Diverged",
            Self::RepositoryNotEmpty => "RepositoryNotEmpty",
            Self::SkipsRefused { .. } => "SkipsRefused",
            Self::RefRaced { .. } => "RefRaced",
            Self::ExportRefMissing { .. } => "ExportRefMissing",
            Self::ExportDiverged { .. } => "ExportDiverged",
            Self::SkillFileNotFound { .. } => "SkillFileNotFound",
            Self::SkillExists { .. } => "SkillExists",
            Self::BadAuthorMap { .. } => "BadAuthorMap",
            Self::JsonUnsupported { .. } => "JsonUnsupported",
        }
    }

    /// The paths a conflict names, for the errors that carry them: an update or a
    /// commit that conflicts, a rebase, revert, or land that does, and two paths that
    /// collide. Empty for every other error.
    #[must_use]
    pub fn paths(&self) -> Vec<String> {
        match self {
            Self::MergeConflict { paths, .. }
            | Self::UpdateConflict { paths }
            | Self::CommitConflict { paths, .. } => {
                paths.iter().map(|path| path.as_str().to_owned()).collect()
            }
            Self::PathCollision { first, second } => vec![first.clone(), second.clone()],
            _ => Vec::new(),
        }
    }
}

/// Words for a list of conflicting paths, as the engine writes them.
fn conflict_summary(paths: &[RepoPath]) -> String {
    graftwood_core::Error::MergeConflict {
        paths: paths.to_vec(),
    }
    .to_string()
}

impl From<graftwood_core::PathError> for Error {
    fn from(error: graftwood_core::PathError) -> Self {
        Self::Engine(error.into())
    }
}

/// The client's standard result type.
pub type Result<T> = std::result::Result<T, Error>;

#[cfg(test)]
mod test;
