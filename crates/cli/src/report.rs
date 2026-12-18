//! What commands return, and how they fail (tasks 5.10 and 5.13, ADR 0038).
//!
//! Every command produces one [`Report`]: text for people and a JSON value for
//! programs. Every failure is a [`CliError`] with a category, which fixes the
//! exit code, a message that names the cause, and where possible the next
//! step. Programs can rely on the exit code and, with `--json`, on the shape
//! of what is printed.

use std::fmt;

use graftwood_client::config::ConfigError;
use graftwood_client::workcopy::WorkError;
use graftwood_client::{ClientError, ErrorCode};
use serde_json::{Value, json};

/// The version of the JSON output. It changes only when an existing field
/// changes meaning or goes away. Adding fields does not change it.
pub const SCHEMA_VERSION: u32 = 1;

/// The exit code of a command that worked but left conflicts for someone to
/// settle (an update, rebase, revert or landing that found conflicts).
pub const EXIT_CONFLICTS: u8 = 3;

/// A command's result.
pub struct Report {
    pub human: String,
    pub data: Value,
    /// 0, or [`EXIT_CONFLICTS`] when the command worked but left conflicts to deal with.
    pub exit: u8,
}

impl Report {
    pub fn new(command: &str, human: String, mut data: Value) -> Self {
        if let Some(map) = data.as_object_mut() {
            map.insert("schema".into(), json!(SCHEMA_VERSION));
            map.insert("command".into(), json!(command));
        }
        Self {
            human,
            data,
            exit: 0,
        }
    }

    pub fn with_exit(mut self, exit: u8) -> Self {
        self.exit = exit;
        self
    }
}

/// The category of a failure, which fixes its exit code.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    /// Something went wrong that the other categories do not describe.
    Failed = 1,
    /// The command line was wrong.
    Usage = 2,
    /// The server could not be reached, or is busy. Trying again may work.
    Unavailable = 4,
    /// The server refused the credentials.
    Unauthorized = 5,
    /// A revision, path, ref or repository does not exist.
    NotFound = 6,
    /// The working copy is not in a state for this: not one, unresolved
    /// conflicts, nothing to commit, changes in the way.
    WorkingCopy = 7,
    /// The server is too old for what was asked.
    Unsupported = 8,
}

impl ErrorKind {
    pub fn code(self) -> u8 {
        self as u8
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Failed => "failed",
            Self::Usage => "usage",
            Self::Unavailable => "unavailable",
            Self::Unauthorized => "unauthorized",
            Self::NotFound => "not_found",
            Self::WorkingCopy => "working_copy",
            Self::Unsupported => "unsupported",
        }
    }
}

#[derive(Debug)]
pub struct CliError {
    pub kind: ErrorKind,
    pub message: String,
    /// What to do about it, when there is something specific.
    pub next: Option<String>,
}

impl CliError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            next: None,
        }
    }

    pub fn next(mut self, step: impl Into<String>) -> Self {
        self.next = Some(step.into());
        self
    }

    pub fn usage(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::Usage, message)
    }

    pub fn to_json(&self) -> Value {
        json!({
            "schema": SCHEMA_VERSION,
            "error": {
                "kind": self.kind.name(),
                "exit_code": self.kind.code(),
                "message": self.message,
                "next": self.next,
            }
        })
    }
}

impl fmt::Display for CliError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.message)?;
        if let Some(next) = &self.next {
            write!(f, "\n  next: {next}")?;
        }
        Ok(())
    }
}

impl From<ClientError> for CliError {
    fn from(err: ClientError) -> Self {
        let message = err.to_string();
        match &err {
            ClientError::Io(_) | ClientError::Closed => Self::new(ErrorKind::Unavailable, message)
                .next("check the server address and that it is running, then try again"),
            ClientError::NotFound(_) => Self::new(ErrorKind::NotFound, message),
            ClientError::Protocol(m) if m.contains("needs protocol version") => {
                Self::new(ErrorKind::Unsupported, message).next("upgrade the server")
            }
            ClientError::Protocol(_) => Self::new(ErrorKind::Failed, message),
            ClientError::Server(e) => match e.code {
                ErrorCode::Unauthorized => Self::new(ErrorKind::Unauthorized, message)
                    .next("set GW_TOKEN, or `token_file` in the configuration"),
                ErrorCode::Forbidden => Self::new(ErrorKind::Unauthorized, message)
                    .next("ask for access to this path, or work in a path you may change"),
                ErrorCode::RateLimited => Self::new(ErrorKind::Unavailable, message)
                    .next("you are over a rate limit: wait a moment, then try again"),
                ErrorCode::Unavailable => {
                    Self::new(ErrorKind::Unavailable, message).next("try again shortly")
                }
                ErrorCode::UnsupportedVersion => {
                    Self::new(ErrorKind::Unsupported, message).next("upgrade gw or the server")
                }
                ErrorCode::MissingChangeset | ErrorCode::MissingBlob => {
                    Self::new(ErrorKind::NotFound, message)
                }
                _ => Self::new(ErrorKind::Failed, message),
            },
        }
    }
}

impl From<graftwood_git::GitError> for CliError {
    fn from(err: graftwood_git::GitError) -> Self {
        use graftwood_git::GitError;
        let message = err.to_string();
        match &err {
            GitError::Io(_) => Self::new(ErrorKind::Failed, message)
                .next("check that the path exists and is readable"),
            GitError::Git(_) => Self::new(ErrorKind::Failed, message)
                .next("check that git is installed and the path is a git repository"),
            GitError::Protocol(_) => Self::new(ErrorKind::Failed, message),
            GitError::Unrepresentable { .. } => Self::new(ErrorKind::Failed, message)
                .next("use --skip-unrepresentable to omit it and continue"),
            GitError::BlobTooLarge { .. } => Self::new(ErrorKind::Failed, message)
                .next("raise the server's max_blob_bytes, or use --skip-unrepresentable"),
            GitError::MissingParent(_) => {
                Self::new(ErrorKind::Failed, message).next("run the import again")
            }
        }
    }
}

impl From<WorkError> for CliError {
    fn from(err: WorkError) -> Self {
        match err {
            WorkError::Client(e) => e.into(),
            WorkError::State(m) => Self::new(ErrorKind::WorkingCopy, m),
            WorkError::Refused(m) => {
                let next = if m.contains("unresolved conflicts") || m.contains("conflict") {
                    Some(
                        "run `gw status`, then `gw resolve <path> --ours|--theirs|--done` for each conflict",
                    )
                } else if m.contains("nothing to commit") {
                    Some("edit some files first, or pass --allow-empty")
                } else {
                    None
                };
                let e = Self::new(ErrorKind::WorkingCopy, m);
                match next {
                    Some(n) => e.next(n),
                    None => e,
                }
            }
            WorkError::Io(e) => Self::new(ErrorKind::Failed, format!("file error: {e}")),
            WorkError::Db(e) => Self::new(
                ErrorKind::WorkingCopy,
                format!("the working copy's state is unreadable: {e}"),
            ),
        }
    }
}

impl From<ConfigError> for CliError {
    fn from(err: ConfigError) -> Self {
        let next = if err.0.contains("no server") {
            Some("pass --server, set GW_SERVER, or put `server = \"host:port\"` in .gw/config.toml")
        } else if err.0.contains("no repository") {
            Some("pass --repo, set GW_REPO, or put `repo = \"name\"` in .gw/config.toml")
        } else {
            None
        };
        let e = Self::usage(err.0);
        match next {
            Some(n) => e.next(n),
            None => e,
        }
    }
}

impl From<std::io::Error> for CliError {
    fn from(err: std::io::Error) -> Self {
        Self::new(ErrorKind::Failed, format!("file error: {err}"))
    }
}
