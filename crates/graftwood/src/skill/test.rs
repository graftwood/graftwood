//! Tests that keep the skill well formed: the embedded table is the directory,
//! the frontmatter is what an installer needs, and every link stays inside.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::FILES;

/// The skill directory as the source tree holds it.
pub(super) fn skill_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("skills/graftwood")
}

/// Every file under `dir`, as paths relative to it with `/` separators.
fn files_under(dir: &Path, prefix: &str, found: &mut BTreeSet<String>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        let path = if prefix.is_empty() {
            name
        } else {
            format!("{prefix}/{name}")
        };
        if entry.file_type().unwrap().is_dir() {
            files_under(&entry.path(), &path, found);
        } else {
            found.insert(path);
        }
    }
}

/// The file `name` of the embedded skill.
pub(super) fn embedded(name: &str) -> &'static str {
    FILES
        .iter()
        .find(|(path, _)| *path == name)
        .map_or_else(|| panic!("{name} is not embedded"), |(_, text)| *text)
}

/// The `name` and `description` of a skill's frontmatter. Only those two keys
/// are allowed, as plain text, with a description that may continue on lines
/// indented by two spaces.
fn frontmatter(text: &str) -> Result<(String, String), String> {
    let mut lines = text.lines();
    if lines.next() != Some("---") {
        return Err("the file does not start with ---".to_owned());
    }
    let mut fields: Vec<(String, String)> = Vec::new();
    loop {
        let line = lines.next().ok_or("the frontmatter is not closed")?;
        if line == "---" {
            break;
        }
        if let Some(rest) = line.strip_prefix("  ") {
            let last = fields.last_mut().ok_or("a continuation with no key")?;
            last.1.push(' ');
            last.1.push_str(rest.trim());
        } else {
            let (key, value) = line
                .split_once(": ")
                .ok_or("a line that is not `key: value`")?;
            fields.push((key.to_owned(), value.trim().to_owned()));
        }
    }
    let keys: Vec<&str> = fields.iter().map(|(key, _)| key.as_str()).collect();
    if keys != ["name", "description"] {
        return Err(format!("the keys are {keys:?}, not name and description"));
    }
    Ok((fields[0].1.clone(), fields[1].1.clone()))
}

#[test]
fn the_embedded_files_are_exactly_the_files_in_the_skill_directory() {
    let mut on_disk = BTreeSet::new();
    files_under(&skill_dir(), "", &mut on_disk);
    let embedded: BTreeSet<String> = FILES.iter().map(|(path, _)| (*path).to_owned()).collect();
    assert_eq!(
        embedded, on_disk,
        "FILES must list every file, and only those"
    );
    for (path, text) in FILES {
        let bytes = std::fs::read_to_string(skill_dir().join(path)).unwrap();
        assert_eq!(*text, bytes, "{path} is embedded as it is on disk");
    }
}

#[test]
fn the_frontmatter_names_the_skill_and_describes_it() {
    let (name, description) = frontmatter(embedded("SKILL.md")).unwrap();
    assert_eq!(name, "graftwood");
    assert_eq!(
        skill_dir().file_name().unwrap().to_str().unwrap(),
        name,
        "the name is the directory's"
    );
    assert!(
        name.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'),
        "lower case and hyphens"
    );
    assert_ne!(description, "");
    assert!(description.len() < 1024, "{} characters", description.len());
}

#[test]
fn the_frontmatter_parser_refuses_what_an_installer_would_not_take() {
    assert!(frontmatter("name: x\n").is_err());
    assert!(frontmatter("---\nname: x\n").is_err());
    assert!(frontmatter("---\nname: x\n---\n").is_err());
    assert!(frontmatter("---\nname: x\ndescription: y\nauthor: z\n---\n").is_err());
    assert!(frontmatter("---\n  stray\n---\n").is_err());
    assert!(frontmatter("---\nno colon\n---\n").is_err());
    let (name, description) = frontmatter("---\nname: x\ndescription: a\n  b\n---\n").unwrap();
    assert_eq!((name.as_str(), description.as_str()), ("x", "a b"));
}

#[test]
fn the_front_door_is_short() {
    assert!(embedded("SKILL.md").lines().count() < 200);
    for (path, text) in FILES {
        assert!(
            text.lines().count() < 500,
            "{path} is {} lines",
            text.lines().count()
        );
    }
}

/// The relative targets of the Markdown links in `text`.
fn links(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("](") {
        let after = &rest[at + 2..];
        let end = after.find(')').unwrap();
        found.push(after[..end].to_owned());
        rest = &after[end..];
    }
    found
}

#[test]
fn every_link_points_inside_the_skill() {
    let names: BTreeSet<&str> = FILES.iter().map(|(path, _)| *path).collect();
    for (path, text) in FILES {
        let base = Path::new(path).parent().unwrap();
        for link in links(text) {
            if link.starts_with("http://") || link.starts_with("https://") {
                continue;
            }
            assert!(!link.starts_with('/'), "{path}: {link} is absolute");
            let target = link.split('#').next().unwrap();
            // A bare `#heading` is a place in this file.
            let joined = if target.is_empty() {
                PathBuf::from(path)
            } else {
                base.join(target)
            };
            let mut parts: Vec<&str> = Vec::new();
            for part in joined.iter().map(|part| part.to_str().unwrap()) {
                match part {
                    "." => {}
                    ".." => assert!(parts.pop().is_some(), "{path}: {link} leaves the skill"),
                    other => parts.push(other),
                }
            }
            assert!(
                names.contains(parts.join("/").as_str()),
                "{path}: {link} is not a file of the skill"
            );
        }
    }
}

#[test]
fn the_link_finder_reads_markdown_links() {
    assert_eq!(
        links("a [x](one.md) b [y](two.md#h)"),
        ["one.md", "two.md#h"]
    );
}

/// A version as `(major, minor, patch)`.
fn version(text: &str) -> (u32, u32, u32) {
    let mut parts = text.split('.').map(|part| part.parse::<u32>().unwrap());
    (
        parts.next().unwrap(),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    )
}

#[test]
fn the_skill_asks_for_no_newer_gw_than_the_next_release() {
    let text = embedded("SKILL.md");
    let needed = text
        .split("Requires gw ")
        .nth(1)
        .and_then(|rest| rest.split(" or later").next())
        .expect("SKILL.md says which gw it requires");
    let minimum = version(needed);
    let (major, minor, patch) = version(env!("CARGO_PKG_VERSION"));
    // The skill ships with the release that first has what it teaches, which
    // is the next one while the feature is new.
    assert!(
        minimum <= (major, minor, patch + 1),
        "the skill asks for gw {needed}, newer than the next release after {major}.{minor}.{patch}"
    );
}

mod commands {
    //! `gw skill print` and `gw skill install`, run through the real parser.

    use std::io::{self, Write};

    use clap::Parser;

    use super::{FILES, embedded, skill_dir};
    use crate::test_support::{scratch, unreachable_server};
    use crate::{Cli, Error, cli, skill};

    /// Runs `gw` with these arguments and a server that is not there, so a
    /// request would fail the run.
    fn gw(args: &[&str]) -> crate::Result<String> {
        let server = unreachable_server();
        let mut all = vec!["gw", "--server", server.as_str()];
        all.extend_from_slice(args);
        let cli = Cli::try_parse_from(all).unwrap();
        let mut out = Vec::new();
        cli::run(&cli, &mut out)?;
        Ok(String::from_utf8(out).unwrap())
    }

    #[test]
    fn print_writes_the_named_file_and_defaults_to_skill_md() {
        assert_eq!(gw(&["skill", "print"]).unwrap(), embedded("SKILL.md"));
        assert_eq!(
            gw(&["skill", "print", "references/recovery.md"]).unwrap(),
            embedded("references/recovery.md")
        );
    }

    #[test]
    fn print_of_an_unknown_file_names_the_files_there_are() {
        let error = gw(&["skill", "print", "nope.md"]).unwrap_err();
        let Error::SkillFileNotFound { name, available } = &error else {
            panic!("{error}");
        };
        assert_eq!(name, "nope.md");
        assert!(
            available.contains("SKILL.md, references/commands.md"),
            "{available}"
        );
        assert!(
            error
                .to_string()
                .starts_with("the skill has no file nope.md; it has: ")
        );
    }

    #[test]
    fn install_writes_every_file_under_a_graftwood_directory() {
        let dir = scratch("skill-install");
        let out = gw(&["skill", "install", "--dir", dir.to_str().unwrap()]).unwrap();
        let target = dir.join("graftwood");
        assert_eq!(
            out,
            format!(
                "wrote {n} of {n} files to {}\n",
                target.display(),
                n = FILES.len()
            )
        );
        for (path, text) in FILES {
            assert_eq!(std::fs::read_to_string(target.join(path)).unwrap(), *text);
        }
        assert_eq!(
            std::fs::read_to_string(target.join("SKILL.md")).unwrap(),
            std::fs::read_to_string(skill_dir().join("SKILL.md")).unwrap()
        );
    }

    #[test]
    fn install_creates_missing_parents_and_leaves_no_staging_file() {
        let dir = scratch("skill-parents").join("a/b/c");
        skill::install(&dir, false).unwrap();
        let mut names = Vec::new();
        for entry in std::fs::read_dir(dir.join("graftwood/references")).unwrap() {
            names.push(entry.unwrap().file_name().into_string().unwrap());
        }
        names.sort();
        assert_eq!(names, ["commands.md", "git.md", "recovery.md"]);
    }

    #[test]
    fn install_is_a_no_op_when_everything_matches() {
        let dir = scratch("skill-noop");
        skill::install(&dir, false).unwrap();
        let file = dir.join("graftwood/SKILL.md");
        let before = std::fs::metadata(&file).unwrap().modified().unwrap();
        let out = gw(&["skill", "install", "--dir", dir.to_str().unwrap()]).unwrap();
        assert_eq!(
            out,
            format!(
                "the skill in {} is up to date\n",
                dir.join("graftwood").display()
            )
        );
        assert_eq!(
            std::fs::metadata(&file).unwrap().modified().unwrap(),
            before
        );
    }

    #[test]
    fn install_refuses_a_directory_that_differs_and_writes_nothing() {
        let dir = scratch("skill-differs");
        let target = dir.join("graftwood");
        std::fs::create_dir_all(target.join("references")).unwrap();
        std::fs::write(target.join("references/recovery.md"), "mine\n").unwrap();
        let error = gw(&["skill", "install", "--dir", dir.to_str().unwrap()]).unwrap_err();
        assert!(
            matches!(&error, Error::SkillExists { path } if path.ends_with("references/recovery.md")),
            "{error}"
        );
        assert!(
            !target.join("SKILL.md").exists(),
            "nothing else was written"
        );
        assert_eq!(
            std::fs::read_to_string(target.join("references/recovery.md")).unwrap(),
            "mine\n"
        );
    }

    #[test]
    fn force_overwrites_the_skills_files_and_nothing_else() {
        let dir = scratch("skill-force");
        let target = dir.join("graftwood");
        skill::install(&dir, false).unwrap();
        std::fs::write(target.join("references/recovery.md"), "mine\n").unwrap();
        std::fs::write(target.join("notes.md"), "keep me\n").unwrap();
        let out = gw(&[
            "skill",
            "install",
            "--dir",
            dir.to_str().unwrap(),
            "--force",
        ])
        .unwrap();
        assert!(
            out.starts_with(&format!("wrote 1 of {} files", FILES.len())),
            "{out}"
        );
        assert_eq!(
            std::fs::read_to_string(target.join("references/recovery.md")).unwrap(),
            embedded("references/recovery.md")
        );
        assert_eq!(
            std::fs::read_to_string(target.join("notes.md")).unwrap(),
            "keep me\n"
        );
    }

    #[test]
    fn install_that_cannot_write_is_an_io_error() {
        let blocker = scratch("skill-blocked").join("file");
        std::fs::write(&blocker, "in the way").unwrap();
        let error = skill::install(&blocker, false).unwrap_err();
        assert!(matches!(error, Error::Io { .. }), "{error}");
    }

    #[test]
    fn install_that_cannot_read_is_an_io_error() {
        let dir = scratch("skill-unreadable");
        // `graftwood` is a file, so looking inside it fails with something
        // other than "not found".
        std::fs::write(dir.join("graftwood"), "a file").unwrap();
        let error = skill::install(&dir, false).unwrap_err();
        assert!(matches!(error, Error::Io { .. }), "{error}");
    }

    /// A writer that fails, for the error from a closed output.
    struct Broken;

    impl Write for Broken {
        fn write(&mut self, _: &[u8]) -> io::Result<usize> {
            Err(io::Error::from(io::ErrorKind::BrokenPipe))
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn a_closed_output_is_an_output_error() {
        let cli = Cli::try_parse_from(["gw", "skill", "print"]).unwrap();
        assert!(matches!(cli::run(&cli, &mut Broken), Err(Error::Output(_))));
    }
}

mod commands_named {
    //! What the skill says about `gw` is checked against `gw`'s own parser.

    use clap::{CommandFactory, Parser};

    use super::FILES;
    use crate::Cli;

    /// One fenced block: its file, the line it starts on, its tag, and its lines.
    pub(super) struct Block {
        pub(super) file: &'static str,
        pub(super) line: usize,
        pub(super) tag: String,
        pub(super) lines: Vec<String>,
    }

    /// Every fenced block of every file.
    pub(super) fn blocks() -> Vec<Block> {
        let mut found = Vec::new();
        for (file, text) in FILES {
            let mut open: Option<Block> = None;
            for (number, line) in text.lines().enumerate() {
                match (line.trim_start().strip_prefix("```"), open.take()) {
                    (Some(_), Some(block)) => found.push(block),
                    (Some(tag), None) => {
                        open = Some(Block {
                            file,
                            line: number + 1,
                            tag: tag.trim().to_owned(),
                            lines: Vec::new(),
                        });
                    }
                    (None, Some(mut block)) => {
                        block.lines.push(line.trim_start().to_owned());
                        open = Some(block);
                    }
                    (None, None) => {}
                }
            }
            assert!(open.is_none(), "{file} ends inside a fenced block");
        }
        found
    }

    /// Splits a command line the way the skill promises it can be read: words
    /// separated by spaces, with double quotes around a word that has spaces.
    fn words(line: &str) -> Result<Vec<String>, String> {
        let mut words = Vec::new();
        let mut current = String::new();
        let mut quoted = false;
        let mut started = false;
        for c in line.chars() {
            match c {
                '"' => {
                    quoted = !quoted;
                    started = true;
                }
                ' ' if !quoted => {
                    if started {
                        words.push(std::mem::take(&mut current));
                        started = false;
                    }
                }
                '\'' | '$' | '|' | '>' | '<' | '&' | ';' | '\\' | '`' if !quoted => {
                    return Err(format!(
                        "`{c}` is shell syntax, which a sh block may not use"
                    ));
                }
                other => {
                    current.push(other);
                    started = true;
                }
            }
        }
        if quoted {
            return Err("an unclosed quote".to_owned());
        }
        if started {
            words.push(current);
        }
        Ok(words)
    }

    #[test]
    fn the_word_splitter_reads_quotes_and_refuses_shell_syntax() {
        assert_eq!(
            words(r#"gw commit -m "two words" --dir ./a"#).unwrap(),
            ["gw", "commit", "-m", "two words", "--dir", "./a"]
        );
        assert_eq!(
            words(r#"gw commit -m """#).unwrap(),
            ["gw", "commit", "-m", ""]
        );
        assert!(words("gw status | wc").is_err());
        assert!(words("gw status > out").is_err());
        assert!(words("gw commit -m \"open").is_err());
        assert!(words("gw status $HOME").is_err());
    }

    #[test]
    fn every_gw_command_line_in_a_sh_block_parses() {
        let mut seen = 0;
        for block in blocks().iter().filter(|block| block.tag == "sh") {
            for (offset, line) in block.lines.iter().enumerate() {
                let at = format!("{}:{}", block.file, block.line + 1 + offset);
                if line.trim().is_empty() {
                    continue;
                }
                let words = words(line).unwrap_or_else(|why| panic!("{at}: {why}"));
                assert_eq!(
                    words.first().map(String::as_str),
                    Some("gw"),
                    "{at}: not a gw command"
                );
                if let Err(error) = Cli::try_parse_from(&words) {
                    panic!("{at}: gw does not accept `{line}`: {error}");
                }
                seen += 1;
            }
        }
        assert!(seen > 5, "the skill shows commands in sh blocks");
    }

    #[test]
    fn a_sh_block_may_not_use_git() {
        for block in blocks().iter().filter(|block| block.tag == "sh") {
            for line in &block.lines {
                assert!(
                    !line.trim_start().starts_with("git"),
                    "{}:{}: git does not belong in a sh block",
                    block.file,
                    block.line
                );
            }
        }
    }

    #[test]
    fn every_block_has_a_tag_the_tests_know() {
        for block in blocks() {
            assert!(
                ["sh", "text", "output"].contains(&block.tag.as_str()),
                "{}:{}: a block tagged `{}` is not read by any test; use sh, text, or output",
                block.file,
                block.line,
                block.tag
            );
        }
    }

    #[test]
    fn every_command_the_skill_names_in_prose_exists() {
        let known: Vec<String> = Cli::command()
            .get_subcommands()
            .map(|command| command.get_name().to_owned())
            .collect();
        let mut seen = 0;
        for (file, text) in FILES {
            for span in text.split('`').skip(1).step_by(2) {
                let mut parts = span.split_whitespace();
                if parts.next() != Some("gw") {
                    continue;
                }
                let Some(word) = parts.next() else { continue };
                if word.starts_with('<')
                    || word.starts_with('-')
                    || word.starts_with(char::is_numeric)
                {
                    continue;
                }
                assert!(
                    known.iter().any(|name| name == word),
                    "{file}: `{span}` names a gw command that does not exist"
                );
                seen += 1;
            }
        }
        assert!(seen > 5);
    }
}

mod recoveries {
    //! Each recovery the skill teaches, performed.

    use super::super::scenarios;

    #[test]
    fn a_commit_that_lost_a_race_needs_nothing() {
        let printed = scenarios::a_commit_that_lost_a_race_needs_nothing();
        assert!(printed.iter().any(|line| line.contains(", landed as ")));
    }

    #[test]
    fn an_update_conflict_is_recovered_by_a_fresh_clone() {
        let printed = scenarios::an_update_conflict_is_recovered_by_a_fresh_clone();
        assert!(
            printed
                .iter()
                .any(|line| line.starts_with("gw: cannot update: "))
        );
    }

    #[test]
    fn an_update_conflict_is_recovered_in_place_by_restoring() {
        let printed = scenarios::an_update_conflict_is_recovered_in_place_by_restoring();
        assert!(printed.iter().any(|line| line == "restored README.md"));
    }

    #[test]
    fn a_commit_conflict_is_recovered_by_a_fresh_clone() {
        let printed = scenarios::a_commit_conflict_is_recovered_by_a_fresh_clone();
        assert!(
            printed
                .iter()
                .any(|line| line.starts_with("gw: cannot land "))
        );
    }

    #[test]
    fn a_path_collision_names_both_paths() {
        let printed = scenarios::a_path_collision_names_both_paths();
        assert!(
            printed
                .iter()
                .any(|line| line.contains("Upper.txt and upper.txt"))
        );
    }

    #[test]
    fn nothing_to_commit_is_not_an_error_to_work_around() {
        let printed = scenarios::nothing_to_commit_is_not_an_error_to_work_around();
        assert!(printed.contains(&"gw: nothing to commit".to_owned()));
    }

    #[test]
    fn a_lost_ref_race_is_retried() {
        let printed = scenarios::a_lost_ref_race_is_retried();
        assert!(
            printed.iter().any(|line| line.contains("409 RefConflict")),
            "{printed:?}"
        );
    }

    #[test]
    fn an_unreachable_server_fails_without_touching_the_working_copy() {
        let printed = scenarios::an_unreachable_server_fails_without_touching_the_working_copy();
        assert!(
            printed
                .iter()
                .any(|line| line.starts_with("gw: request to ")),
            "{printed:?}"
        );
    }

    #[test]
    fn git_history_goes_in_and_comes_out() {
        let printed = scenarios::git_history_goes_in_and_comes_out();
        assert!(
            printed
                .iter()
                .any(|line| line.starts_with("exported 2 changesets"))
        );
    }

    #[test]
    fn a_directory_that_is_not_a_working_copy_is_cloned() {
        let printed = scenarios::a_directory_that_is_not_a_working_copy_is_cloned();
        assert!(
            printed
                .iter()
                .any(|line| line.contains("is not a gw working copy"))
        );
        assert!(
            printed
                .iter()
                .any(|line| line.contains("already holds a working copy or other files"))
        );
    }
}

mod truth {
    //! What the skill says about errors and output is checked against `gw`.

    use std::collections::BTreeSet;

    use super::super::scenarios;
    use super::{FILES, embedded};
    use crate::Error;

    /// The error variants a command in the working loop can return, by the name
    /// `references/recovery.md` gives them. The `match` below has no wildcard, so
    /// a new `Error` variant does not compile until it is put on one side or the
    /// other, and every name it returns must be in this list.
    const LOOP_ERRORS: &[&str] = &[
        "Request",
        "IncompatibleProtocol",
        "UpdateConflict",
        "CommitConflict",
        "UnsafePath",
        "PathCollision",
        "NotAWorkingCopy",
        "AlreadyExists",
        "BadState",
        "NothingToCommit",
        "InsecureUrl",
        "BadCaFile",
        "BadRemote",
        "Credentials",
        "WrongRepository",
        "NothingToRestore",
        "JsonUnsupported",
        "BadMetadata",
    ];

    /// Which name an error is taught under, or `None` when no command in the
    /// working loop returns it.
    #[allow(dead_code, reason = "its match is checked at compile time")]
    fn taught_as(error: &Error) -> Option<&'static str> {
        match error {
            Error::Request { .. } => Some("Request"),
            Error::IncompatibleProtocol { .. } => Some("IncompatibleProtocol"),
            Error::UpdateConflict { .. } => Some("UpdateConflict"),
            Error::CommitConflict { .. } => Some("CommitConflict"),
            Error::UnsafePath { .. } => Some("UnsafePath"),
            Error::PathCollision { .. } => Some("PathCollision"),
            Error::NotAWorkingCopy(_) => Some("NotAWorkingCopy"),
            Error::AlreadyExists(_) => Some("AlreadyExists"),
            Error::BadState { .. } => Some("BadState"),
            Error::NothingToCommit => Some("NothingToCommit"),
            Error::InsecureUrl { .. } => Some("InsecureUrl"),
            Error::BadCaFile { .. } => Some("BadCaFile"),
            Error::BadRemote { .. } => Some("BadRemote"),
            Error::Credentials { .. } => Some("Credentials"),
            Error::WrongRepository { .. } => Some("WrongRepository"),
            Error::NothingToRestore { .. } => Some("NothingToRestore"),
            Error::JsonUnsupported { .. } => Some("JsonUnsupported"),
            Error::BadMetadata { .. } => Some("BadMetadata"),
            // Reported as the server's code, in the table by its own name.
            // The server's own code, taught by its name in the table; rebase,
            // revert, and land (`MergeConflict`), which are not in the loop;
            // bad data from something that is not a Graftwood server, a bad
            // path or object the engine refuses, a file that cannot be read or
            // written, a name that is not UTF-8, and a closed output, each of
            // which prints its own message and has no step beyond reading it;
            // and `gw git` and `gw skill`, taught in `references/git.md` and
            // `commands.md`.
            Error::Server { .. }
            | Error::MergeConflict { .. }
            | Error::Decode { .. }
            | Error::Engine(_)
            | Error::Io { .. }
            | Error::NonUtf8Path(_)
            | Error::Output(_)
            | Error::GitFailed { .. }
            | Error::BadGitObject { .. }
            | Error::TooManyChanges { .. }
            | Error::NotAnImportRef { .. }
            | Error::Diverged { .. }
            | Error::RepositoryNotEmpty
            | Error::SkipsRefused { .. }
            | Error::RefRaced { .. }
            | Error::ExportRefMissing { .. }
            | Error::ExportDiverged { .. }
            | Error::SkillFileNotFound { .. }
            | Error::SkillExists { .. }
            | Error::BadAuthorMap { .. } => None,
        }
    }

    /// The errors of `gw git` that `references/git.md` names.
    const GIT_ERRORS: &[&str] = &[
        "RepositoryNotEmpty",
        "NotAnImportRef",
        "Diverged",
        "ExportDiverged",
    ];

    /// The codes a Graftwood server sends in an error body, from the table in
    /// `graftwood-server`'s `api/failure.rs`.
    const SERVER_CODES: &[&str] = &[
        "NotFound",
        "RefConflict",
        "MergeConflict",
        "StorageError",
        "CorruptStore",
        "CorruptObject",
        "LimitExceeded",
        "NotOnFirstParentLine",
        "InvalidPath",
        "InvalidChange",
        "Malformed",
        "Unavailable",
        "Unauthenticated",
        "PermissionDenied",
    ];

    /// The backticked words of `text` that are written in CamelCase.
    fn camel_words(text: &str) -> BTreeSet<String> {
        text.split('`')
            .skip(1)
            .step_by(2)
            .filter(|word| {
                word.chars().all(|c| c.is_ascii_alphanumeric())
                    && word.chars().next().is_some_and(|c| c.is_ascii_uppercase())
                    && word.chars().skip(1).any(|c| c.is_ascii_lowercase())
                    && word.chars().skip(1).any(|c| c.is_ascii_uppercase())
            })
            .map(str::to_owned)
            .collect()
    }

    #[test]
    fn every_error_in_the_loop_has_a_row() {
        let recovery = embedded("references/recovery.md");
        for name in LOOP_ERRORS {
            assert!(
                recovery.contains(&format!("`{name}`")),
                "recovery.md does not teach {name}"
            );
        }
        assert!(
            recovery.contains("RefConflict"),
            "the server's code is taught too"
        );
    }

    #[test]
    fn every_name_the_skill_gives_is_a_real_error() {
        let allowed: BTreeSet<&str> = LOOP_ERRORS
            .iter()
            .chain(SERVER_CODES)
            .chain(GIT_ERRORS)
            .copied()
            .collect();
        for (file, text) in FILES {
            for word in camel_words(text) {
                assert!(
                    allowed.contains(word.as_str()),
                    "{file}: `{word}` is not an error of gw or a code of the server"
                );
            }
        }
    }

    #[test]
    fn the_camel_case_finder_ignores_what_is_not_a_name() {
        let found = camel_words("`UpdateConflict` `gw` `SKILL.md` `HEAD` `main` `NotFound` text");
        assert_eq!(
            found.into_iter().collect::<Vec<_>>(),
            ["NotFound", "UpdateConflict"]
        );
    }

    /// A line as the skill and the scenarios can be compared: ids, URLs, absolute
    /// paths, and numbers replaced by `<id>`, `<url>`, `<path>`, and `<n>`.
    fn normalize(line: &str) -> String {
        let words: Vec<String> = line
            .split(' ')
            .map(|word| {
                let trimmed = word.trim_end_matches([':', ',']);
                let tail = &word[trimmed.len()..];
                let shape = if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit())
                {
                    "<id>".to_owned()
                } else if trimmed.len() == 40 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
                    "<sha>".to_owned()
                } else if trimmed.starts_with("http://") {
                    "<url>".to_owned()
                } else if trimmed.starts_with('/') {
                    "<path>".to_owned()
                } else {
                    let mut out = String::new();
                    let mut in_digits = false;
                    for c in trimmed.chars() {
                        if c.is_ascii_digit() {
                            if !in_digits {
                                out.push_str("<n>");
                            }
                            in_digits = true;
                        } else {
                            in_digits = false;
                            out.push(c);
                        }
                    }
                    out
                };
                format!("{shape}{tail}")
            })
            .collect();
        words.join(" ")
    }

    #[test]
    fn normalizing_hides_what_changes_between_runs() {
        let id = "a".repeat(64);
        assert_eq!(
            normalize(&format!(
                "committed 12 changes as {id}, landed as {id} with 3 changes"
            )),
            "committed <n> changes as <id>, landed as <id> with <n> changes"
        );
        assert_eq!(
            normalize("gw: /tmp/x/y is not a gw working copy (no .gw/state)"),
            "gw: <path> is not a gw working copy (no .gw/state)"
        );
        assert_eq!(
            normalize("gw: http://127.0.0.1:80/v1/land answered 409 RefConflict: moved"),
            "gw: <url> answered <n> RefConflict: moved"
        );
        assert_eq!(normalize("gw: <id> and <url>"), "gw: <id> and <url>");
    }

    #[test]
    fn every_output_line_the_skill_quotes_was_printed() {
        let mut printed: BTreeSet<String> = BTreeSet::new();
        for lines in [
            scenarios::a_commit_that_lost_a_race_needs_nothing(),
            scenarios::an_update_conflict_is_recovered_by_a_fresh_clone(),
            scenarios::an_update_conflict_is_recovered_in_place_by_restoring(),
            scenarios::a_commit_conflict_is_recovered_by_a_fresh_clone(),
            scenarios::a_path_collision_names_both_paths(),
            scenarios::nothing_to_commit_is_not_an_error_to_work_around(),
            scenarios::a_lost_ref_race_is_retried(),
            scenarios::an_unreachable_server_fails_without_touching_the_working_copy(),
            scenarios::a_directory_that_is_not_a_working_copy_is_cloned(),
            scenarios::git_history_goes_in_and_comes_out(),
        ] {
            printed.extend(lines.iter().map(|line| normalize(line)));
        }
        let mut checked = 0;
        for block in super::commands_named::blocks()
            .iter()
            .filter(|b| b.tag == "output")
        {
            for line in &block.lines {
                if line.trim().is_empty() {
                    continue;
                }
                assert!(
                    printed.contains(&normalize(line)),
                    "{}:{}: no scenario printed `{line}`",
                    block.file,
                    block.line
                );
                checked += 1;
            }
        }
        assert!(checked >= 8, "the skill quotes output ({checked} lines)");
    }
}
