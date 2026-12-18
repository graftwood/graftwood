//! `gw`: the graftwood client.

mod commands;
mod ctx;
mod export;
mod nfs;
mod report;
mod schema;
mod skill;
mod timefmt;
mod udiff;
mod verify;

use std::collections::HashMap;
use std::path::PathBuf;
use std::process::ExitCode;

use clap::{Parser, Subcommand};
use graftwood_client::config::FileConfig;
use graftwood_client::workcopy::Resolution;

use ctx::Ctx;
use report::{CliError, Report};

/// A client for graftwood: check out, edit, commit and land without ever
/// holding the whole repository.
#[derive(Parser)]
#[command(name = "gw", version = graftwood_core::VERSION, about, long_about = None)]
struct Cli {
    /// Print one JSON document on stdout instead of text, for programs.
    #[arg(long, global = true)]
    json: bool,
    /// Run as if started in this directory.
    #[arg(short = 'C', global = true, value_name = "DIR")]
    chdir: Option<PathBuf>,
    /// The server (host:port, tls://host:port or unix:/path).
    #[arg(long, global = true, value_name = "ADDR")]
    server: Option<String>,
    /// The repository.
    #[arg(long, global = true, value_name = "NAME")]
    repo: Option<String>,
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Create a working copy of a revision (a ref name, a full changeset ID).
    Checkout {
        rev: String,
        dir: Option<PathBuf>,
        /// Only these directories (and the files above them). Repeatable.
        #[arg(long = "sparse", value_name = "DIR")]
        sparse: Vec<String>,
    },
    /// Show what changed in the working copy.
    Status,
    /// Discard local changes to files, putting them back as in the base.
    Restore {
        #[arg(required = true)]
        paths: Vec<String>,
    },
    /// Show the changes as a unified diff.
    Diff { paths: Vec<String> },
    /// Show history, of the repository or of one path.
    Log {
        path: Option<String>,
        #[arg(long, default_value = "@")]
        rev: String,
        #[arg(short = 'n', long, default_value_t = 20)]
        limit: usize,
    },
    /// Show who last changed each line of a file.
    Blame {
        path: String,
        #[arg(long, default_value = "@")]
        rev: String,
    },
    /// Create a changeset from the working copy's changes.
    Commit {
        #[arg(short, long)]
        message: String,
        /// Commit only these files or directories.
        paths: Vec<String>,
        /// Also land the new changeset on main.
        #[arg(long)]
        land: bool,
        #[arg(long)]
        allow_empty: bool,
    },
    /// Move the working copy to another revision (default: main), keeping local changes.
    Update {
        #[arg(default_value = "main")]
        rev: String,
    },
    /// Settle a conflict left by an update.
    Resolve {
        path: String,
        /// Keep the local version.
        #[arg(long, conflicts_with_all = ["theirs", "done"])]
        ours: bool,
        /// Take the incoming version.
        #[arg(long, conflicts_with_all = ["ours", "done"])]
        theirs: bool,
        /// The file has been edited to the wanted result (the default).
        #[arg(long, conflicts_with_all = ["ours", "theirs"])]
        done: bool,
    },
    /// Move main to include a changeset (default: the working copy's base).
    Land {
        #[arg(default_value = "@")]
        rev: String,
        #[arg(long, default_value = "main")]
        target: String,
    },
    /// Rebase the working copy's base onto a revision (default: main) on the server.
    Rebase {
        #[arg(default_value = "main")]
        onto: String,
    },
    /// Create a changeset that undoes another.
    Revert {
        rev: String,
        #[arg(long, default_value = "main")]
        onto: String,
    },
    /// Serve a read-only virtual checkout over NFS: files are fetched only when read.
    Mount {
        #[arg(default_value = "main")]
        rev: String,
        /// Port to listen on (0 picks a free one).
        #[arg(long, default_value_t = 0)]
        port: u16,
        /// Address to listen on.
        #[arg(long, default_value = "127.0.0.1")]
        bind: String,
    },
    /// Compare a revision with a base, the way a review or CI wants it: the
    /// changes HEAD made since it left BASE (against their merge base). Needs no
    /// working copy.
    Compare {
        /// The branch or revision being compared against, usually main.
        base: String,
        /// The revision with the changes.
        head: String,
        /// Also print the changes as a unified diff.
        #[arg(long)]
        patch: bool,
    },
    /// Print the best common ancestor(s) of two revisions. Needs no working copy.
    MergeBase { a: String, b: String },
    /// Say whether one revision is part of another's history. Needs no working copy.
    IsAncestor {
        ancestor: String,
        descendant: String,
    },
    /// Find files by a path pattern (`*` within a directory, `**` across them) at a revision.
    Search {
        pattern: String,
        #[arg(long, default_value = "main")]
        rev: String,
        #[arg(short = 'i', long)]
        ignore_case: bool,
        #[arg(short = 'n', long, default_value_t = 100)]
        limit: usize,
    },
    /// List the refs.
    Refs,
    /// Write the history to a git repository.
    Export {
        /// The git repository to write into.
        path: PathBuf,
        /// Only this ref (default: main and release/*).
        #[arg(long)]
        r#ref: Option<String>,
        /// Create the git repository if it does not exist.
        #[arg(long)]
        init: bool,
    },
    /// Check that an imported repository still matches git.
    VerifyImport {
        /// The git repository to compare against.
        path: PathBuf,
        /// Check every branch and tag, not only main and release/*.
        #[arg(long)]
        all_refs: bool,
        /// Ignore paths and modes the model cannot hold.
        #[arg(long)]
        skip_unrepresentable: bool,
        /// Check the whole tree of every Nth commit.
        #[arg(long, default_value_t = 1)]
        every: usize,
        /// Compare the content of this many files per checked tree.
        #[arg(long, default_value_t = 1)]
        content: usize,
        /// Compare blame for this many files at each tip.
        #[arg(long, default_value_t = 1)]
        blame: usize,
    },
    /// Import a git repository's history through the server.
    Import {
        /// The git repository to read.
        path: Option<PathBuf>,
        /// Fetch this remote URL into a temporary mirror and import it.
        #[arg(long)]
        remote: Option<String>,
        /// Import every branch and tag as unlanded history, not only main and release/*.
        #[arg(long)]
        all_refs: bool,
        /// Skip entries the model cannot hold instead of failing, and report them.
        #[arg(long)]
        skip_unrepresentable: bool,
        /// The server's blob size limit (defaults to MAX_BLOB_SIZE); set it to
        /// limits.max_blob_bytes when the server is configured lower.
        #[arg(long)]
        max_blob_bytes: Option<u64>,
    },
    /// Print what `--json` output and exit codes look like, as JSON.
    Schema,
    /// Write the man page and shell completions into DIR (used when packaging).
    #[command(hide = true)]
    Docs { dir: PathBuf },
    /// The agent skill: install it for agent tools, or print it.
    Skill {
        #[command(subcommand)]
        action: SkillAction,
    },
    /// Choose which directories the working copy holds: list, set DIR..., add DIR...
    Sparse {
        #[arg(value_parser = ["list", "set", "add"])]
        action: String,
        dirs: Vec<String>,
    },
}

#[derive(Subcommand)]
enum SkillAction {
    /// Copy the skill, matched to this version of gw, where agent tools look for skills.
    Install {
        /// Into ~/.claude/skills (the default).
        #[arg(long, conflicts_with_all = ["project", "to"])]
        user: bool,
        /// Into .claude/skills of the working copy (or the current directory).
        #[arg(long, conflicts_with_all = ["user", "to"])]
        project: bool,
        /// Into this skills directory.
        #[arg(long, value_name = "DIR", conflicts_with_all = ["user", "project"])]
        to: Option<PathBuf>,
        /// Replace a copy that was edited or was not written by gw.
        #[arg(long)]
        force: bool,
    },
    /// Print the whole skill as one document.
    Print,
}

fn print(report: &Report, json: bool) {
    if json {
        println!(
            "{}",
            serde_json::to_string_pretty(&report.data).expect("JSON values print")
        );
    } else {
        print!("{}", report.human);
    }
}

fn run(cli: Cli) -> Result<Report, CliError> {
    let json = cli.json;
    let dir = match cli.chdir {
        Some(d) => d,
        None => std::env::current_dir()?,
    };
    let ctx = Ctx {
        dir,
        flags: FileConfig {
            server: cli.server,
            repo: cli.repo,
            ..FileConfig::default()
        },
        env: std::env::vars().collect::<HashMap<_, _>>(),
    };
    match cli.command {
        Command::Checkout { rev, dir, sparse } => commands::checkout_cmd(&ctx, &rev, dir, sparse),
        Command::Status => commands::status_cmd(&ctx),
        Command::Restore { paths } => commands::restore_cmd(&ctx, paths),
        Command::Diff { paths } => commands::diff_cmd(&ctx, paths),
        Command::Log { path, rev, limit } => commands::log_cmd(&ctx, &rev, path, limit),
        Command::Blame { path, rev } => commands::blame_cmd(&ctx, &path, &rev),
        Command::Commit {
            message,
            paths,
            land,
            allow_empty,
        } => commands::commit_cmd(&ctx, message, paths, land, allow_empty),
        Command::Update { rev } => commands::update_cmd(&ctx, &rev),
        Command::Resolve {
            path,
            ours,
            theirs,
            done: _,
        } => {
            let how = if ours {
                Resolution::Ours
            } else if theirs {
                Resolution::Theirs
            } else {
                Resolution::Edited
            };
            commands::resolve_cmd(&ctx, &path, how)
        }
        Command::Land { rev, target } => commands::land_cmd(&ctx, &rev, &target),
        Command::Rebase { onto } => commands::rebase_cmd(&ctx, &onto),
        Command::Revert { rev, onto } => commands::revert_cmd(&ctx, &rev, &onto),
        Command::Skill { action } => match action {
            SkillAction::Print => Ok(skill::print()),
            SkillAction::Install {
                user: _,
                project,
                to,
                force,
            } => {
                let place = match (project, to) {
                    (_, Some(dir)) => skill::Place::Dir(dir),
                    (true, None) => skill::Place::Project,
                    (false, None) => skill::Place::User,
                };
                let root = ctx
                    .working_copy()
                    .map(|wc| wc.root().to_path_buf())
                    .unwrap_or_else(|_| ctx.dir.clone());
                skill::install(place, &root, &ctx.env, force)
            }
        },
        Command::Mount { rev, port, bind } => {
            commands::mount_cmd(&ctx, &rev, &bind, port, &|report| print(report, json))?;
            Ok(Report::new(
                "mount",
                "stopped\n".into(),
                serde_json::json!({"stopped": true}),
            ))
        }
        Command::Compare { base, head, patch } => commands::compare_cmd(&ctx, &base, &head, patch),
        Command::MergeBase { a, b } => commands::merge_base_cmd(&ctx, &a, &b),
        Command::IsAncestor {
            ancestor,
            descendant,
        } => commands::is_ancestor_cmd(&ctx, &ancestor, &descendant),
        Command::Search {
            pattern,
            rev,
            ignore_case,
            limit,
        } => commands::search_cmd(&ctx, &pattern, &rev, ignore_case, limit),
        Command::Refs => commands::refs_cmd(&ctx),
        Command::Import {
            path,
            remote,
            all_refs,
            skip_unrepresentable,
            max_blob_bytes,
        } => commands::import_cmd(
            &ctx,
            path.as_deref(),
            remote.as_deref(),
            all_refs,
            skip_unrepresentable,
            max_blob_bytes,
        ),
        Command::Export { path, r#ref, init } => export::export_cmd(&ctx, &path, r#ref, init),
        Command::VerifyImport {
            path,
            all_refs,
            skip_unrepresentable,
            every,
            content,
            blame,
        } => verify::verify_import_cmd(
            &ctx,
            &path,
            all_refs,
            skip_unrepresentable,
            every,
            content,
            blame,
        ),
        Command::Docs { dir } => {
            write_docs(&dir)?;
            Ok(Report::new(
                "docs",
                format!(
                    "wrote gw.1, gw.bash, _gw and gw.fish to {}\n",
                    dir.display()
                ),
                serde_json::json!({"dir": dir.display().to_string()}),
            ))
        }
        Command::Schema => Ok(Report::new(
            "schema",
            serde_json::to_string_pretty(&schema::describe()).expect("JSON values print") + "\n",
            schema::describe(),
        )),
        Command::Sparse { action, dirs } => commands::sparse_cmd(&ctx, &action, dirs),
    }
}

/// Write the man page and shell completions for `gw` (task 11.7).
fn write_docs(dir: &std::path::Path) -> Result<(), CliError> {
    use clap::CommandFactory;
    use clap_complete::Shell;

    std::fs::create_dir_all(dir)?;
    let mut command = Cli::command();
    let mut page = Vec::new();
    clap_mangen::Man::new(command.clone()).render(&mut page)?;
    std::fs::write(dir.join("gw.1"), page)?;
    for (shell, name) in [
        (Shell::Bash, "gw.bash"),
        (Shell::Zsh, "_gw"),
        (Shell::Fish, "gw.fish"),
    ] {
        let mut file = std::fs::File::create(dir.join(name))?;
        clap_complete::generate(shell, &mut command, "gw", &mut file);
    }
    Ok(())
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let json = cli.json;
    match run(cli) {
        Ok(report) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&report.data).expect("JSON values print")
                );
            } else {
                print!("{}", report.human);
            }
            ExitCode::from(report.exit)
        }
        Err(err) => {
            if json {
                println!(
                    "{}",
                    serde_json::to_string_pretty(&err.to_json()).expect("JSON values print")
                );
            } else {
                eprintln!("gw: {err}");
            }
            ExitCode::from(err.kind.code())
        }
    }
}
