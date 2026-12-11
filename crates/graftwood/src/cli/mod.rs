//! Command-line parsing and dispatch.
//!
//! [`Cli`] is the parsed command line; [`run`] executes it and writes the
//! result to any [`Write`], so commands are tested without spawning a process.

mod access;
mod blame;

use std::io::Write;
use std::path::{Path, PathBuf};

use clap::{Parser, Subcommand};
use graftwood_core::{Change, DiffRequest, LogRequest, PROTOCOL_VERSION, RepoPath};

use crate::{Error, Link, Result, ServerClient, commands, skill, workcopy};

/// The server `gw` talks to when neither `--server` nor `GRAFTWOOD_SERVER`
/// is set: a local `graftwood-server` on its default port.
pub const DEFAULT_SERVER: &str = "http://127.0.0.1:7878";

/// The parsed `gw` command line.
#[derive(Debug, Clone, PartialEq, Eq, Parser)]
#[command(name = "gw", version, about = "The Graftwood command-line client")]
#[non_exhaustive]
pub struct Cli {
    /// Base URL of the Graftwood server. Without it, the working copy's remote, then
    /// the user's (see `gw remote`), then `http://127.0.0.1:7878`.
    #[arg(long, global = true, env = "GRAFTWOOD_SERVER")]
    pub server: Option<String>,

    /// The node daemon's socket. Without it, `gw` looks for the daemon at
    /// `$XDG_RUNTIME_DIR/graftwood/daemon.sock`, or
    /// `/tmp/graftwood-<uid>/daemon.sock`, and uses it when it forwards to
    /// `--server`. `off` means no daemon.
    #[arg(long, global = true, env = "GRAFTWOOD_DAEMON")]
    pub daemon: Option<String>,

    /// Talk to the server directly, even when a daemon is running.
    #[arg(long, global = true)]
    pub no_daemon: bool,

    /// A PEM file of the certificates to trust for an `https://` server, in place
    /// of the built-in roots. A private server's certificate then cannot be
    /// replaced by one from a public authority. There is no way to skip
    /// verification.
    #[arg(long, global = true, env = "GRAFTWOOD_CA_FILE")]
    pub ca_file: Option<PathBuf>,

    /// Allow plain `http://` to a host that is not this machine. Without it a
    /// request that would cross a network unencrypted is refused.
    #[arg(long, global = true)]
    pub allow_insecure_http: bool,

    /// Scan working copies of fewer tracked files than this instead of asking
    /// the daemon's journal what changed. The default is 8000 on macOS, where
    /// the journal's freshness check waits about 11 ms for `FSEvents`, and 0
    /// elsewhere. `0` always uses the journal.
    #[arg(long, global = true, env = "GRAFTWOOD_JOURNAL_MIN_FILES")]
    pub journal_min_files: Option<usize>,

    /// Print one JSON document to standard output instead of text, and on failure one
    /// JSON object to standard error. Supported by `status`, `commit`, `update`, `clone`,
    /// `restore`, `log`, and `diff`; any other command refuses it.
    #[arg(long, global = true)]
    pub json: bool,

    /// The command to run.
    #[command(subcommand)]
    pub command: Command,
}

impl Cli {
    /// A client for `server`: through the daemon this command line points at,
    /// or finds, when it forwards to `server`, and directly otherwise.
    fn client(&self, server: &str) -> ServerClient {
        self.link().client(server)
    }

    /// The server this command line talks to: `--server` or `GRAFTWOOD_SERVER`, else
    /// the remote of the working copy it runs in, else the user's, else the local
    /// default.
    pub(crate) fn server(&self) -> String {
        crate::remote::resolve(self.server.as_deref(), Some(Path::new(".")), DEFAULT_SERVER).0
    }

    /// Where this command line looks for a daemon.
    fn link(&self) -> Link {
        Link::find(self.daemon.as_deref(), self.no_daemon)
            .with_journal_floor(self.journal_min_files)
            .with_named_server(self.server.as_deref())
            .with_tls(crate::client::Tls::new(
                self.ca_file.clone(),
                self.allow_insecure_http,
            ))
    }
}

/// The ref commands read and move when `--ref` is not given.
pub const DEFAULT_REF: &str = "main";

/// The author recorded when neither `--author` nor `GRAFTWOOD_AUTHOR` is set.
pub const DEFAULT_AUTHOR: &str = "gw";

/// What `gw git` can do.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
#[non_exhaustive]
pub enum GitCommand {
    /// Import a git branch's first-parent history as changesets, one per
    /// commit, and keep up with new commits when run again. The repository
    /// must be empty of other history; the git repository is only read.
    Import {
        /// The git repository: a git directory or a working tree.
        repo: PathBuf,
        /// The branch to import; the one `HEAD` is on by default.
        #[arg(long)]
        branch: Option<String>,
        /// The ref to write; `git/<branch>` by default.
        #[arg(long = "ref")]
        ref_name: Option<String>,
        /// Read everything and report what would happen, writing nothing.
        #[arg(long)]
        dry_run: bool,
        /// Fail, writing nothing, if any entry cannot be imported: a
        /// submodule, a path that is not valid UTF-8, a file too large.
        #[arg(long)]
        strict: bool,
        /// Import only changes at or under this directory.
        #[arg(long)]
        paths: Option<String>,
        /// A file of `old = new` lines mapping git identities (`Name <email>`
        /// or an email alone) to authors.
        #[arg(long)]
        author_map: Option<PathBuf>,
    },
    /// Write a ref's history into a git repository as commits, one per
    /// changeset, onto a branch that follows the ref; run again, it adds only
    /// what is new. It reads the server, writes only objects, the branch, and
    /// `refs/notes/graftwood` in the git repository, and never rewrites a
    /// commit.
    Export {
        /// The git repository: a git directory or a working tree.
        repo: PathBuf,
        /// The ref to export.
        #[arg(long = "ref", default_value = DEFAULT_REF)]
        ref_name: String,
        /// The branch that follows the ref; `graftwood/<ref>` by default.
        #[arg(long)]
        branch: Option<String>,
        /// Export only this directory, as a repository whose root it is.
        #[arg(long)]
        paths: Option<String>,
        /// The host of the email invented for an author that gave none.
        #[arg(long, default_value = commands::DEFAULT_EMAIL_DOMAIN)]
        email_domain: String,
        /// Create a bare repository at the path when it does not exist.
        #[arg(long)]
        init: bool,
        /// Fail, writing nothing, if any path would be left out: a path with
        /// a `.git` component, or a `.gitmodules` symlink.
        #[arg(long)]
        strict: bool,
        /// Build every tree from the whole snapshot instead of from the
        /// parent's tree, which is slower and checks the incremental path.
        #[arg(long)]
        verify: bool,
        /// Plan and report what would happen, writing nothing.
        #[arg(long)]
        dry_run: bool,
    },
}

/// What `gw remote` can do.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
#[non_exhaustive]
pub enum RemoteCommand {
    /// Set the remote, replacing any. It is stored in this working copy's
    /// `.gw/config`, or in your user config with `--user` (or outside a working copy).
    /// It does not contact the server, and refuses a URL that carries a user name or
    /// password.
    Set {
        /// The server's URL: `https://...`, `http://...`, or `unix:PATH`.
        url: String,
        /// Store it in the user's config instead of this working copy's.
        #[arg(long)]
        user: bool,
    },
    /// Ask the remote for its version and check that its protocol binds.
    Check,
}

/// What `gw skill` can do.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
#[non_exhaustive]
pub enum SkillCommand {
    /// Print a file of the agent skill that is built into this `gw`, which is
    /// the text that matches it. Makes no request.
    Print {
        /// A path inside the skill, such as `references/recovery.md`.
        #[arg(default_value = "SKILL.md")]
        file: String,
    },
    /// Write the agent skill to `DIR/graftwood`, creating what is missing and
    /// never deleting. Refuses, writing nothing, when a file there differs from
    /// this `gw`'s, unless `--force`. Makes no request.
    Install {
        /// Where skills live for the agent: `.claude/skills` by default.
        #[arg(long, default_value = ".claude/skills")]
        dir: PathBuf,
        /// Overwrite files of the skill that differ.
        #[arg(long)]
        force: bool,
    },
}

/// The commands `gw` understands.
#[derive(Debug, Clone, PartialEq, Eq, Subcommand)]
#[non_exhaustive]
pub enum Command {
    /// Print the client and protocol versions.
    Version,
    /// Ask the server for its version and check that its protocol binds.
    ServerInfo,
    /// Show or set the one remote: the server a working copy, or you, talk to.
    /// With no subcommand, prints the URL that would be used, or says none is set.
    Remote {
        /// What to do.
        #[command(subcommand)]
        command: Option<RemoteCommand>,
    },
    /// Record a directory as the repository's first changeset and create the
    /// ref; the directory becomes a working copy.
    Import {
        /// The directory to import.
        #[arg(default_value = ".")]
        dir: PathBuf,
        /// The ref to create.
        #[arg(long = "ref", default_value = DEFAULT_REF)]
        ref_name: String,
        /// The changeset message.
        #[arg(short, long, default_value = "import")]
        message: String,
        /// Who the changeset is attributed to.
        #[arg(long, env = "GRAFTWOOD_AUTHOR", default_value = DEFAULT_AUTHOR)]
        author: String,
    },
    /// Print or install the agent skill that teaches `gw`.
    Skill {
        /// What to do.
        #[command(subcommand)]
        command: SkillCommand,
    },
    /// Work with git repositories.
    Git {
        /// What to do.
        #[command(subcommand)]
        command: GitCommand,
    },
    /// Record every change in a working copy and land it on its ref,
    /// rebasing it if another writer got there first, and take in what they
    /// changed. Talks to the server the working copy came from.
    Commit {
        /// The changeset message.
        #[arg(short, long)]
        message: String,
        /// The working copy.
        #[arg(long, default_value = ".")]
        dir: PathBuf,
        /// Who the changeset is attributed to.
        #[arg(long, env = "GRAFTWOOD_AUTHOR", default_value = DEFAULT_AUTHOR)]
        author: String,
        /// Record agent context on the changeset as `agent.KEY=VALUE`, such as
        /// `--meta agent.model=claude-opus-5-5`; repeatable. A value is a short identifier
        /// (at most 256 bytes, one line), never prompt text. `GRAFTWOOD_AGENT_NAME`, `_MODEL`,
        /// `_SESSION`, and `_TASK` set `agent.name`, `agent.model`, `agent.session`, and
        /// `agent.task` for every commit; `--meta` wins for a key both set. With neither,
        /// nothing is recorded.
        #[arg(long = "meta", value_name = "agent.KEY=VALUE")]
        meta: Vec<String>,
    },
    /// Print one changeset: its author, time, parents, metadata, and message. Without
    /// `--json` the lines are `changeset`, `author`, `created_at`, one `parent` per parent, one
    /// `meta KEY: VALUE` per metadata entry, a blank line, and the message.
    Show {
        /// A changeset id or a ref name.
        changeset: String,
    },
    /// Print what a commit would record: one `A <path>` (untracked), `M
    /// <path>` (changed), or `D <path>` (gone) line per path. Does not contact
    /// the server.
    Status {
        /// The working copy.
        #[arg(long, default_value = ".")]
        dir: PathBuf,
        /// Also say, on a last line starting `# `, whether the whole tree was
        /// scanned or only what the daemon named, and why.
        #[arg(long)]
        verbose: bool,
    },
    /// Put paths back to what the working copy was made from, dropping the local change
    /// to each: a changed or deleted file is written back from its base, and a file
    /// added locally is removed. A directory covers everything under it. Prints
    /// `restored <path>` or `removed <path>` per path, and nothing for an unchanged one.
    /// A path that names no tracked file and no local file fails, writing nothing. The
    /// dropped change is not kept.
    Restore {
        /// The paths to restore, files or directories, relative to the working copy.
        #[arg(required = true)]
        paths: Vec<String>,
        /// The working copy.
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    /// Bring a working copy to its ref's current tip, keeping local edits
    /// that do not collide with what changed. Fails, writing nothing, when a
    /// changed path also has a local change.
    Update {
        /// The working copy.
        #[arg(long, default_value = ".")]
        dir: PathBuf,
    },
    /// Fetch a ref's snapshot into a new working copy, or only one directory
    /// of it with `--path`.
    Clone {
        /// `DEST`, or `URL DEST` to clone from a server and record it as the working
        /// copy's remote. `DEST` must be absent or empty.
        #[arg(required = true, num_args = 1..=2, value_name = "[URL] DEST")]
        args: Vec<String>,
        /// The ref to clone.
        #[arg(long = "ref", default_value = DEFAULT_REF)]
        ref_name: String,
        /// Fetch only this directory (or file) of the snapshot.
        #[arg(long)]
        path: Option<String>,
    },
    /// Store a token for the server, read from standard input, after the server accepts it. The
    /// token is kept in the credentials file for that server's origin only, and sent nowhere else.
    Login,
    /// Remove the token stored for the server.
    Logout,
    /// Say who the server thinks you are and what your token may do.
    Whoami,
    /// For each line of a file, say which changeset last wrote it: one `<short id> <author>
    /// <line>) <text>` line per line. With `--json`, the runs of lines, each with its changeset's
    /// author and metadata (so `agent.model` shows). Follows the first-parent history of the
    /// path; a rename starts a new history.
    Blame {
        /// The file, relative to the repository root.
        path: String,
        /// The ref or changeset to blame the file at.
        #[arg(long = "ref", default_value = DEFAULT_REF)]
        ref_name: String,
    },
    /// Print first-parent history, newest first: one `<id> <subject>` line
    /// per changeset.
    Log {
        /// Where to start: a changeset id or a ref name.
        #[arg(default_value = DEFAULT_REF)]
        from: String,
        /// Stop before this changeset (an id or a ref name), which must be on
        /// the first-parent line.
        #[arg(long)]
        until: Option<String>,
        /// Only the changesets that changed this file or anything under this
        /// directory.
        #[arg(long)]
        path: Option<String>,
    },
    /// Print the changes from one snapshot to another: one `U <path>`
    /// (added or modified) or `D <path>` (deleted) line per change.
    Diff {
        /// The snapshot to diff from: a changeset id or a ref name.
        from: String,
        /// The snapshot to diff to: a changeset id or a ref name.
        to: String,
        /// Only changes to these files or under these directories; repeatable.
        #[arg(long)]
        path: Vec<String>,
    },
    /// Replay a changeset onto another and print the id of the result.
    Rebase {
        /// The changeset to replay: an id or a ref name.
        changeset: String,
        /// The changeset to replay it onto: an id or a ref name.
        onto: String,
    },
    /// Move a ref to include a changeset, rebasing it after every lost race.
    Land {
        /// The changeset to land: an id or a ref name.
        changeset: String,
        /// The ref to move.
        #[arg(long = "ref", default_value = DEFAULT_REF)]
        ref_name: String,
    },
    /// Undo a changeset on top of a ref's tip and land the result.
    Revert {
        /// The changeset to undo: an id or a ref name.
        changeset: String,
        /// The ref to revert on.
        #[arg(long = "ref", default_value = DEFAULT_REF)]
        ref_name: String,
        /// The revert's message; the default is `Revert "<subject>"`.
        #[arg(short, long)]
        message: Option<String>,
        /// Who the revert is attributed to.
        #[arg(long, env = "GRAFTWOOD_AUTHOR", default_value = DEFAULT_AUTHOR)]
        author: String,
    },
}

/// Runs `cli`, writing its output to `out`.
///
/// # Errors
///
/// Returns the [`ServerClient`] error for commands that reach a server,
/// [`Error::Io`] and the working-copy variants for commands that touch the
/// disk, and [`Error::Output`] when writing to `out` fails.
pub fn run(cli: &Cli, out: &mut impl Write) -> Result<()> {
    if cli.json
        && let Some(command) = json_unsupported(&cli.command)
    {
        return Err(Error::JsonUnsupported { command });
    }
    match &cli.command {
        Command::Version => print_version(cli, out),
        Command::ServerInfo => print_server_info(cli, out),
        Command::Import {
            dir,
            ref_name,
            message,
            author,
        } => print_import(cli, dir, ref_name, author, message, out),
        Command::Remote { command } => print_remote(cli, command.as_ref(), out),
        Command::Git { command } => print_git(cli, command, out),
        Command::Skill { command } => print_skill(command, out),
        Command::Commit {
            message,
            dir,
            author,
            meta,
        } => print_commit(cli, dir, author, message, meta, out),
        Command::Show { changeset } => print_show(cli, changeset, out),
        Command::Blame { path, ref_name } => blame::print_blame(cli, path, ref_name, out),
        Command::Login => access::print_login(cli, &mut std::io::stdin().lock(), out),
        Command::Logout => access::print_logout(cli, out),
        Command::Whoami => access::print_whoami(cli, out),
        Command::Status { dir, verbose } => print_status(cli, dir, *verbose, out),
        Command::Update { dir } => print_update(cli, dir, out),
        Command::Restore { paths, dir } => print_restore(cli, dir, paths, out),
        Command::Clone {
            args,
            ref_name,
            path,
        } => print_clone(cli, args, ref_name, path.as_deref(), out),
        Command::Log { from, until, path } => {
            let client = cli.client(&cli.server());
            print_log(
                &client,
                from,
                until.as_deref(),
                path.as_deref(),
                cli.json,
                out,
            )
        }
        Command::Diff { from, to, path } => {
            print_diff(&cli.client(&cli.server()), from, to, path, cli.json, out)
        }
        Command::Rebase { changeset, onto } => print_rebase(cli, changeset, onto, out),
        Command::Land {
            changeset,
            ref_name,
        } => print_land(
            &cli.client(&cli.server()),
            changeset,
            ref_name,
            cli.json,
            out,
        ),
        Command::Revert {
            changeset,
            ref_name,
            message,
            author,
        } => {
            let client = cli.client(&cli.server());
            let message = message.as_deref();
            print_revert(&client, changeset, ref_name, author, message, cli.json, out)
        }
    }
}

/// The command's name when it has no JSON form.
fn json_unsupported(command: &Command) -> Option<&'static str> {
    Some(match command {
        Command::Status { .. }
        | Command::Commit { .. }
        | Command::Update { .. }
        | Command::Clone { .. }
        | Command::Restore { .. }
        | Command::Log { .. }
        | Command::Diff { .. }
        | Command::Show { .. }
        | Command::Blame { .. }
        | Command::Login
        | Command::Logout
        | Command::Whoami
        | Command::Version
        | Command::ServerInfo
        | Command::Remote { .. }
        | Command::Import { .. }
        | Command::Rebase { .. }
        | Command::Land { .. }
        | Command::Revert { .. } => return None,
        Command::Git { .. } => "git",
        Command::Skill { .. } => "skill",
    })
}

/// Writes `value` as one line of JSON.
pub(super) fn emit(out: &mut impl Write, value: &serde_json::Value) -> Result<()> {
    writeln!(out, "{value}").map_err(Error::Output)
}

/// The one line of JSON `gw --json` prints to standard error when `error` ends a command:
/// `{"error":{"code":...,"message":...}}`, with `paths` when the error carries them.
#[must_use]
pub fn error_json(error: &Error) -> String {
    let mut body = serde_json::json!({ "code": error.code(), "message": error.to_string() });
    let paths = error.paths();
    if !paths.is_empty() {
        body["paths"] = serde_json::json!(paths);
    }
    serde_json::json!({ "error": body }).to_string()
}

/// `gw version`: this client's version and the protocol it speaks.
fn print_version(cli: &Cli, out: &mut impl Write) -> Result<()> {
    let (major, minor) = PROTOCOL_VERSION;
    if cli.json {
        return emit(
            out,
            &serde_json::json!({ "version": env!("CARGO_PKG_VERSION"), "protocol": [major, minor] }),
        );
    }
    writeln!(
        out,
        "gw {} (protocol {major}.{minor})",
        env!("CARGO_PKG_VERSION")
    )
    .map_err(Error::Output)
}

/// `gw import`: how many files became the ref's first changeset.
fn print_import(
    cli: &Cli,
    dir: &Path,
    ref_name: &str,
    author: &str,
    message: &str,
    out: &mut impl Write,
) -> Result<()> {
    let client = cli.client(&cli.server());
    let (info, files) = commands::import(&client, dir, ref_name, author, message)?;
    if cli.json {
        return emit(
            out,
            &serde_json::json!({ "changeset": info.id.to_string(), "files": files, "ref": ref_name }),
        );
    }
    writeln!(out, "imported {files} files as {} on {ref_name}", info.id).map_err(Error::Output)
}

/// `gw rebase`: the id of the rebased changeset.
fn print_rebase(cli: &Cli, changeset: &str, onto: &str, out: &mut impl Write) -> Result<()> {
    let client = cli.client(&cli.server());
    let id = commands::rebase(&client, changeset, onto)?;
    if cli.json {
        return emit(out, &serde_json::json!({ "id": id.to_string() }));
    }
    writeln!(out, "{id}").map_err(Error::Output)
}

/// `gw show`: one changeset, as text or JSON.
fn print_show(cli: &Cli, changeset: &str, out: &mut impl Write) -> Result<()> {
    let client = cli.client(&cli.server());
    let id = commands::resolve(&client, changeset)?;
    let record = client.changeset(id)?;
    let parents: Vec<String> = record
        .changeset
        .parents
        .iter()
        .map(ToString::to_string)
        .collect();
    if cli.json {
        return emit(
            out,
            &serde_json::json!({
                "changeset": record.info.id.to_string(),
                "author": record.changeset.author,
                "message": record.changeset.message,
                "created_at": record.changeset.created_at,
                "parents": parents,
                "metadata": record.changeset.metadata,
            }),
        );
    }
    let mut lines = vec![
        format!("changeset {}", record.info.id),
        format!("author {}", record.changeset.author),
        format!("created_at {}", record.changeset.created_at),
    ];
    lines.extend(parents.iter().map(|parent| format!("parent {parent}")));
    lines.extend(
        record
            .changeset
            .metadata
            .iter()
            .map(|(key, value)| format!("meta {key}: {value}")),
    );
    let mut text = lines.join("\n");
    text.push_str("\n\n");
    text.push_str(&record.changeset.message);
    if !text.ends_with('\n') {
        text.push('\n');
    }
    out.write_all(text.as_bytes()).map_err(Error::Output)
}

/// `gw commit`: what was recorded and where it landed.
fn print_commit(
    cli: &Cli,
    dir: &Path,
    author: &str,
    message: &str,
    meta: &[String],
    out: &mut impl Write,
) -> Result<()> {
    // Checked before anything is committed: a refused `--meta` leaves the working copy alone.
    let metadata = crate::context::agent_metadata(meta, |name| std::env::var(name).ok())?;
    let done = commands::commit_with(&cli.link(), dir, author, message, metadata)?;
    if cli.json {
        return emit(
            out,
            &serde_json::json!({
                "changeset": done.changeset.to_string(),
                "landed": done.landed.to_string(),
                "changes": done.changes,
                "updated": done.updated,
            }),
        );
    }
    if done.landed == done.changeset {
        writeln!(
            out,
            "committed {} changes as {}",
            done.changes, done.changeset
        )
    } else {
        writeln!(
            out,
            "committed {} changes as {}, landed as {} with {} changes from others",
            done.changes, done.changeset, done.landed, done.updated
        )
    }
    .map_err(Error::Output)
}

/// `gw status`: one `<letter> <path>` line per change, and with `verbose` a
/// last line, starting `# `, saying how the tree was examined.
fn print_status(cli: &Cli, dir: &Path, verbose: bool, out: &mut impl Write) -> Result<()> {
    let found = commands::status(&cli.link(), dir)?;
    if cli.json {
        let changes: Vec<_> = found
            .marks
            .iter()
            .map(|(mark, path)| {
                let change = match mark {
                    commands::Mark::Added => "added",
                    commands::Mark::Modified => "modified",
                    commands::Mark::Deleted => "deleted",
                };
                serde_json::json!({ "path": path, "change": change })
            })
            .collect();
        let mut document = serde_json::json!({ "changes": changes });
        if verbose {
            document["basis"] = serde_json::json!(found.basis.to_string());
        }
        return emit(out, &document);
    }
    for (mark, path) in &found.marks {
        writeln!(out, "{} {path}", mark.letter()).map_err(Error::Output)?;
    }
    if verbose {
        writeln!(out, "# {}", found.basis).map_err(Error::Output)?;
    }
    Ok(())
}

/// `gw update`: what it took in, or that there was nothing.
fn print_update(cli: &Cli, dir: &Path, out: &mut impl Write) -> Result<()> {
    let done = commands::update(&cli.link(), dir)?;
    if cli.json {
        return emit(
            out,
            &serde_json::json!({
                "base": done.base.to_string(),
                "changes": done.changes,
                "up_to_date": done.changes == 0,
            }),
        );
    }
    if done.changes == 0 {
        writeln!(out, "Already up to date").map_err(Error::Output)
    } else {
        writeln!(out, "updated {} changes to {}", done.changes, done.base).map_err(Error::Output)
    }
}

/// `gw log`: one `<id> <subject>` line per changeset.
fn print_log(
    client: &ServerClient,
    from: &str,
    until: Option<&str>,
    path: Option<&str>,
    json: bool,
    out: &mut impl Write,
) -> Result<()> {
    // Check the path before any network call.
    let path = path.map(RepoPath::new).transpose()?;
    let mut request = LogRequest::new(commands::resolve(client, from)?);
    request.until = until
        .map(|until| commands::resolve(client, until))
        .transpose()?;
    request.path = path;
    let mut listed = Vec::new();
    commands::log(client, request, |summary| {
        if json {
            listed.push(serde_json::json!({
                "id": summary.id.to_string(),
                "lsn": summary.lsn,
                "author": summary.author,
                "message": summary.message,
                "created_at": summary.created_at,
            }));
            return Ok(());
        }
        let subject = summary.message.lines().next().unwrap_or_default();
        writeln!(out, "{} {subject}", summary.id).map_err(Error::Output)
    })?;
    if json {
        emit(out, &serde_json::json!({ "changesets": listed }))?;
    }
    Ok(())
}

/// `gw diff`: one `U <path>` or `D <path>` line per change.
fn print_diff(
    client: &ServerClient,
    from: &str,
    to: &str,
    paths: &[String],
    json: bool,
    out: &mut impl Write,
) -> Result<()> {
    let paths = paths
        .iter()
        .map(RepoPath::new)
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let from = commands::resolve(client, from)?;
    let mut request = DiffRequest::new(from, commands::resolve(client, to)?);
    request.paths = paths;
    let mut listed = Vec::new();
    commands::diff(client, request, |change| {
        if json {
            let kind = match change {
                Change::Delete { .. } => "delete",
                Change::Upsert { .. } => "upsert",
            };
            listed.push(serde_json::json!({ "path": change.path().as_str(), "change": kind }));
            return Ok(());
        }
        let mark = match change {
            Change::Delete { .. } => 'D',
            Change::Upsert { .. } => 'U',
        };
        writeln!(out, "{mark} {}", change.path()).map_err(Error::Output)
    })?;
    if json {
        emit(out, &serde_json::json!({ "changes": listed }))?;
    }
    Ok(())
}

/// `gw land`: says where the ref moved, or that it already held the change.
fn print_land(
    client: &ServerClient,
    changeset: &str,
    ref_name: &str,
    json: bool,
    out: &mut impl Write,
) -> Result<()> {
    let landed = commands::land(client, changeset, ref_name)?;
    if json {
        return emit(
            out,
            &serde_json::json!({
                "landed": landed.landed.to_string(),
                "ref": ref_name,
                "version": landed.ref_version,
                "moved": landed.moved,
            }),
        );
    }
    if landed.moved {
        writeln!(
            out,
            "landed {} on {ref_name} at version {}",
            landed.landed, landed.ref_version
        )
    } else {
        writeln!(out, "{ref_name} already holds {}", landed.landed)
    }
    .map_err(Error::Output)
}

/// `gw revert`: says what landed, or that the ref already undoes the change.
fn print_revert(
    client: &ServerClient,
    changeset: &str,
    ref_name: &str,
    author: &str,
    message: Option<&str>,
    json: bool,
    out: &mut impl Write,
) -> Result<()> {
    let outcome = commands::revert(client, changeset, ref_name, author, message)?;
    if json {
        let (reverted, landed) = match &outcome {
            Some((id, landed)) => (*id, Some(landed.landed.to_string())),
            None => (commands::resolve(client, changeset)?, None),
        };
        return emit(
            out,
            &serde_json::json!({
                "reverted": reverted.to_string(),
                "landed": landed,
                "ref": ref_name,
                "moved": landed.is_some(),
            }),
        );
    }
    if let Some((id, landed)) = outcome {
        writeln!(out, "reverted {id} as {} on {ref_name}", landed.landed)
    } else {
        let id = commands::resolve(client, changeset)?;
        writeln!(out, "{ref_name} already undoes {id}")
    }
    .map_err(Error::Output)
}

/// Runs `gw restore`, printing one line per path it changed.
fn print_restore(cli: &Cli, dir: &Path, paths: &[String], out: &mut impl Write) -> Result<()> {
    let restored = commands::restore(&cli.link(), dir, paths)?;
    if cli.json {
        let listed: Vec<_> = restored
            .iter()
            .map(|item| match item {
                commands::Restored::File(path) => {
                    serde_json::json!({ "path": path, "action": "restored" })
                }
                commands::Restored::Removed(path) => {
                    serde_json::json!({ "path": path, "action": "removed" })
                }
            })
            .collect();
        return emit(out, &serde_json::json!({ "paths": listed }));
    }
    for item in restored {
        match item {
            commands::Restored::File(path) => writeln!(out, "restored {path}"),
            commands::Restored::Removed(path) => writeln!(out, "removed {path}"),
        }
        .map_err(Error::Output)?;
    }
    Ok(())
}

/// Runs `gw clone [URL] DEST`: the server it came from becomes the working copy's remote.
fn print_clone(
    cli: &Cli,
    args: &[String],
    ref_name: &str,
    path: Option<&str>,
    out: &mut impl Write,
) -> Result<()> {
    let sparse = path.map(RepoPath::new).transpose()?;
    let dest = PathBuf::from(args.last().map_or("", String::as_str));
    let source = match args {
        [url, _] => {
            crate::remote::validate(url)?;
            url.clone()
        }
        _ => cli.server(),
    };
    let client = cli.client(&source);
    let (target, files) = commands::clone(&client, ref_name, &dest, sparse.as_ref())?;
    crate::remote::write(&crate::remote::working_copy_config(&dest), &source)?;
    if cli.json {
        return emit(
            out,
            &serde_json::json!({
                "changeset": target.to_string(),
                "files": files,
                "dest": dest.display().to_string(),
                "remote": source,
            }),
        );
    }
    writeln!(
        out,
        "cloned {files} files of {target} into {}",
        dest.display()
    )
    .map_err(Error::Output)
}

/// Runs `gw remote`.
fn print_remote(cli: &Cli, command: Option<&RemoteCommand>, out: &mut impl Write) -> Result<()> {
    let here = Path::new(".");
    match command {
        None => {
            let (url, source) =
                crate::remote::resolve(cli.server.as_deref(), Some(here), DEFAULT_SERVER);
            if cli.json {
                let (shown, name) = match source {
                    crate::remote::Source::Flag => (Some(url), "flag"),
                    crate::remote::Source::WorkingCopy => (Some(url), "working_copy"),
                    crate::remote::Source::State => (Some(url), "state"),
                    crate::remote::Source::User => (Some(url), "user"),
                    crate::remote::Source::Default => (None, "default"),
                };
                return emit(out, &serde_json::json!({ "remote": shown, "source": name }));
            }
            match source {
                crate::remote::Source::Default => {
                    writeln!(out, "no remote is set (the default is {url})")
                }
                _ => writeln!(out, "{url}"),
            }
        }
        Some(RemoteCommand::Set { url, user }) => {
            let path = if *user || !workcopy::is_working_copy(here) {
                crate::remote::user_config().ok_or_else(|| Error::BadRemote {
                    url: url.clone(),
                    reason: "there is no home directory to keep the user's config in".to_owned(),
                })?
            } else {
                crate::remote::working_copy_config(here)
            };
            crate::remote::write(&path, url)?;
            if cli.json {
                return emit(
                    out,
                    &serde_json::json!({ "remote": url, "path": path.display().to_string() }),
                );
            }
            writeln!(out, "remote set to {url} in {}", path.display())
        }
        Some(RemoteCommand::Check) => return print_server_info(cli, out),
    }
    .map_err(Error::Output)
}

/// `gw server-info` and `gw remote check`: the server's version and protocol.
fn print_server_info(cli: &Cli, out: &mut impl Write) -> Result<()> {
    let server = cli.server();
    let info = cli.client(&server).info()?;
    let (major, minor) = info.protocol_version;
    if cli.json {
        return emit(
            out,
            &serde_json::json!({
                "server": server,
                "server_version": info.server_version,
                "protocol": [major, minor],
            }),
        );
    }
    writeln!(
        out,
        "{server}: graftwood-server {} (protocol {major}.{minor})",
        info.server_version
    )
    .map_err(Error::Output)
}

/// Runs `gw skill` and prints what it did.
fn print_skill(command: &SkillCommand, out: &mut impl Write) -> Result<()> {
    match command {
        SkillCommand::Print { file } => out.write_all(skill::file(file)?.as_bytes()),
        SkillCommand::Install { dir, force } => {
            let done = skill::install(dir, *force)?;
            if done.written == 0 {
                writeln!(out, "the skill in {} is up to date", done.dir.display())
            } else {
                writeln!(
                    out,
                    "wrote {} of {} files to {}",
                    done.written,
                    done.written + done.unchanged,
                    done.dir.display()
                )
            }
        }
    }
    .map_err(Error::Output)
}

/// Runs `gw git` and prints its summary.
fn print_git(cli: &Cli, command: &GitCommand, out: &mut impl Write) -> Result<()> {
    let client = cli.client(&cli.server());
    match command {
        GitCommand::Import {
            repo,
            branch,
            ref_name,
            dry_run,
            strict,
            paths,
            author_map,
        } => {
            let args = commands::GitImport {
                repo,
                branch: branch.as_deref(),
                ref_name: ref_name.as_deref(),
                dry_run: *dry_run,
                strict: *strict,
                paths: paths.as_deref(),
                author_map: author_map.as_deref(),
            };
            let (ref_name, summary) = commands::git_import(&client, &args)?;
            out.write_all(commands::report(&summary, &ref_name, *dry_run).as_bytes())
        }
        GitCommand::Export {
            repo,
            ref_name,
            branch,
            paths,
            email_domain,
            init,
            strict,
            verify,
            dry_run,
        } => {
            let args = commands::GitExport {
                repo,
                ref_name,
                branch: branch.as_deref(),
                paths: paths.as_deref(),
                email_domain,
                init: *init,
                strict: *strict,
                verify: *verify,
                mode: if *dry_run {
                    commands::Mode::DryRun
                } else {
                    commands::Mode::Write
                },
            };
            let (branch, summary) = commands::git_export(&client, &args)?;
            out.write_all(commands::export_report(&summary, ref_name, &branch).as_bytes())
        }
    }
    .map_err(Error::Output)
}

#[cfg(test)]
mod test;
