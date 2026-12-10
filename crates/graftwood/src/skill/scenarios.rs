//! Each recovery the skill teaches, performed against a real server.
//!
//! One function per row of `references/recovery.md`. Each does exactly what the
//! row tells an agent to do, through the real command parser, and ends by
//! showing the working copy is clean. It returns the lines `gw` printed, which
//! the tests compare with the output the skill quotes.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use clap::Parser;
use graftwood_core::{
    Change, CreateChangeset, EntryKind, ObjectKind, RepoPath, UpdateRef, object_id,
};

use crate::test_support::{real_server, scratch, unreachable_server};
use crate::{Cli, Error, ServerClient, cli};

/// A server, a directory to work in, and a record of what `gw` printed.
pub(super) struct World {
    base: String,
    root: PathBuf,
    /// Every line `gw` printed to standard output, or, for a failure, `gw: `
    /// and the message it printed to standard error.
    pub(super) printed: Vec<String>,
}

impl World {
    /// A server holding `files`, on the ref `main`.
    pub(super) fn with(name: &str, files: &[(&str, &str)]) -> Self {
        let world = Self::empty(name, real_server());
        world.publish(files);
        world
    }

    /// A server with no history at all.
    pub(super) fn bare(name: &str) -> Self {
        Self::empty(name, real_server())
    }

    fn empty(name: &str, base: String) -> Self {
        Self {
            base,
            root: scratch(name),
            printed: Vec::new(),
        }
    }

    /// A directory inside the world's own.
    pub(super) fn dir(&self, name: &str) -> PathBuf {
        self.root.join(name)
    }

    fn client(&self) -> ServerClient {
        ServerClient::new(self.base.clone())
    }

    /// Creates the ref `main` (or extends it) with `files`, straight on the
    /// server, so paths this disk could not hold apart can be published.
    fn publish(&self, files: &[(&str, &str)]) {
        let client = self.client();
        let blobs: Vec<_> = files
            .iter()
            .map(|(_, body)| {
                (
                    object_id(ObjectKind::Blob, body.as_bytes()),
                    body.as_bytes().to_vec(),
                )
            })
            .collect();
        crate::commands::upload(&client, &blobs).unwrap();
        let changes = files
            .iter()
            .zip(&blobs)
            .map(|((path, _), (blob, _))| Change::Upsert {
                path: RepoPath::new(*path).unwrap(),
                kind: EntryKind::File,
                blob: *blob,
            })
            .collect();
        let parent = client.get_ref("main").ok().map(|value| value.target);
        let request = CreateChangeset::new(parent.into_iter().collect(), changes, "setup", "setup");
        let info = client.create_changeset(&request).unwrap();
        client
            .update_ref("main", UpdateRef::new(parent, info.id))
            .unwrap();
    }

    /// Runs `gw` with these arguments against this world's server, records
    /// what it printed, and returns it or the error it would have printed.
    pub(super) fn gw(&mut self, args: &[&str]) -> Result<String, Error> {
        let server = self.base.clone();
        let mut all = vec!["gw", "--server", server.as_str(), "--no-daemon"];
        all.extend_from_slice(args);
        let parsed = Cli::try_parse_from(all).unwrap();
        let mut out = Vec::new();
        let result = cli::run(&parsed, &mut out);
        let text = String::from_utf8(out).unwrap();
        match result {
            Ok(()) => {
                self.printed.extend(text.lines().map(str::to_owned));
                Ok(text)
            }
            Err(error) => {
                self.printed.push(format!("gw: {error}"));
                Err(error)
            }
        }
    }

    /// Clones `main` into `name` (limited to `path` when given).
    pub(super) fn clone_into(&mut self, name: &str, path: Option<&str>) -> PathBuf {
        let dest = self.dir(name);
        let dest_arg = dest.to_str().unwrap().to_owned();
        let mut args = vec!["clone", dest_arg.as_str()];
        if let Some(path) = path {
            args.extend(["--path", path]);
        }
        self.gw(&args).unwrap();
        dest
    }

    /// `gw status` of a working copy: empty when it is clean.
    pub(super) fn status(&mut self, dir: &Path) -> String {
        self.gw(&["status", "--dir", dir.to_str().unwrap()])
            .unwrap()
    }

    /// `gw commit` in `dir`.
    pub(super) fn commit(&mut self, dir: &Path, message: &str) -> Result<String, Error> {
        self.gw(&["commit", "-m", message, "--dir", dir.to_str().unwrap()])
    }

    /// `gw update` in `dir`.
    pub(super) fn update(&mut self, dir: &Path) -> Result<String, Error> {
        self.gw(&["update", "--dir", dir.to_str().unwrap()])
    }

    /// Asserts that `dir` is clean and equals a fresh clone of the ref.
    pub(super) fn assert_current(&mut self, dir: &Path) {
        assert_eq!(self.status(dir), "", "{} has changes", dir.display());
        let fresh = self.clone_into("verify", None);
        assert_eq!(
            tree(dir),
            tree(&fresh),
            "{} is not the ref's snapshot",
            dir.display()
        );
        fs::remove_dir_all(&fresh).unwrap();
    }
}

/// Every file under `dir` outside `.gw`, as `(path, bytes)`.
fn tree(dir: &Path) -> Vec<(String, Vec<u8>)> {
    fn walk(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        for entry in fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            let relative = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .to_owned();
            if relative == ".gw" {
                continue;
            }
            if path.is_dir() {
                walk(root, &path, out);
            } else {
                out.push((relative, fs::read(&path).unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

fn write(dir: &Path, path: &str, text: &str) {
    let full = dir.join(path);
    fs::create_dir_all(full.parent().unwrap()).unwrap();
    fs::write(full, text).unwrap();
}

const FILES: &[(&str, &str)] = &[
    ("README.md", "# project\n"),
    ("src/lib.rs", "pub fn a() {}\n"),
    ("docs/guide.md", "guide\n"),
];

/// "landed as … with K changes from others" is success, and nothing more is
/// needed.
pub(super) fn a_commit_that_lost_a_race_needs_nothing() -> Vec<String> {
    let mut world = World::with("skill-race", FILES);
    let first = world.clone_into("first", None);
    let second = world.clone_into("second", None);
    write(&first, "a.txt", "a\n");
    write(&second, "b.txt", "b\n");
    world.commit(&first, "first").unwrap();
    let out = world.commit(&second, "second").unwrap();
    assert!(out.contains(", landed as "), "{out}");
    assert_eq!(fs::read_to_string(second.join("a.txt")).unwrap(), "a\n");
    world.assert_current(&second);
    world.printed
}

/// The recipe both conflict rows give: keep the edit, clone again, reapply the
/// edit to what the fresh clone holds, commit from there.
fn reapply(world: &mut World, edited: &Path, aside: &Path) -> PathBuf {
    fs::create_dir_all(aside).unwrap();
    fs::copy(edited.join("README.md"), aside.join("README.md")).unwrap();
    let fresh = world.clone_into("fresh", None);
    // The edit was a line added at the end; add it to the new content.
    let mine = fs::read_to_string(aside.join("README.md")).unwrap();
    let mut theirs = fs::read_to_string(fresh.join("README.md")).unwrap();
    theirs.push_str(mine.lines().last().unwrap());
    theirs.push('\n');
    fs::write(fresh.join("README.md"), theirs).unwrap();
    world.commit(&fresh, "my edit, on the new content").unwrap();
    fresh
}

/// `gw update` refuses on a path that changed on both sides.
pub(super) fn an_update_conflict_is_recovered_by_a_fresh_clone() -> Vec<String> {
    let mut world = World::with("skill-update-conflict", FILES);
    let theirs = world.clone_into("theirs", None);
    let mine = world.clone_into("mine", None);
    write(&theirs, "README.md", "# project\nthe other writer's line\n");
    world.commit(&theirs, "their readme").unwrap();
    write(&mine, "README.md", "# project\nmy line\n");
    let before = tree(&mine);

    let error = world.update(&mine).unwrap_err();
    assert!(
        matches!(&error, Error::UpdateConflict { paths } if paths.len() == 1),
        "{error}"
    );
    assert_eq!(tree(&mine), before, "nothing was written");

    let aside = world.dir("aside");
    let fresh = reapply(&mut world, &mine, &aside);
    let text = fs::read_to_string(fresh.join("README.md")).unwrap();
    assert!(
        text.contains("the other writer's line") && text.contains("my line"),
        "{text}"
    );
    world.assert_current(&fresh);
    world.printed
}

/// The same refusal, recovered in place: set the edit aside, `gw restore` the conflicting
/// path, update, and put the edit back on the new content.
pub(super) fn an_update_conflict_is_recovered_in_place_by_restoring() -> Vec<String> {
    let mut world = World::with("skill-update-restore", FILES);
    let theirs = world.clone_into("theirs", None);
    let mine = world.clone_into("mine", None);
    write(&theirs, "README.md", "# project\nthe other writer's line\n");
    world.commit(&theirs, "their readme").unwrap();
    write(&mine, "README.md", "# project\nmy line\n");
    write(&mine, "src/lib.rs", "pub fn a() {}\n// my other edit\n");
    let error = world.update(&mine).unwrap_err();
    assert!(
        matches!(&error, Error::UpdateConflict { paths } if paths.len() == 1),
        "{error}"
    );

    // 1. Keep the edit outside the working copy.
    let aside = world.dir("aside");
    fs::create_dir_all(&aside).unwrap();
    fs::copy(mine.join("README.md"), aside.join("README.md")).unwrap();
    // 2. Drop the local change to the conflicting path only.
    let printed = world
        .gw(&["restore", "README.md", "--dir", mine.to_str().unwrap()])
        .unwrap();
    assert_eq!(printed, "restored README.md\n");
    // 3. The update now goes through, and the other edit is still there.
    world.update(&mine).unwrap();
    assert!(
        fs::read_to_string(mine.join("src/lib.rs"))
            .unwrap()
            .contains("my other edit"),
        "a path that was not named keeps its change"
    );
    // 4. Put the edit back on the new content, by hand.
    let kept = fs::read_to_string(aside.join("README.md")).unwrap();
    let mut text = fs::read_to_string(mine.join("README.md")).unwrap();
    assert!(text.contains("the other writer's line"));
    text.push_str(kept.lines().last().unwrap());
    text.push('\n');
    fs::write(mine.join("README.md"), text).unwrap();
    assert_eq!(world.status(&mine), "M README.md\nM src/lib.rs\n");
    world.commit(&mine, "my edits, on the new content").unwrap();
    world.assert_current(&mine);
    world.printed
}

/// `gw commit` refuses when another writer changed the same path.
pub(super) fn a_commit_conflict_is_recovered_by_a_fresh_clone() -> Vec<String> {
    let mut world = World::with("skill-commit-conflict", FILES);
    let theirs = world.clone_into("theirs", None);
    let mine = world.clone_into("mine", None);
    write(&theirs, "README.md", "# project\nthe other writer's line\n");
    world.commit(&theirs, "their readme").unwrap();
    write(&mine, "README.md", "# project\nmy line\n");
    let before = tree(&mine);

    let error = world.commit(&mine, "mine").unwrap_err();
    assert!(
        matches!(&error, Error::CommitConflict { paths, .. } if paths.len() == 1),
        "{error}"
    );
    assert_eq!(tree(&mine), before, "the working copy is untouched");

    let aside = world.dir("aside");
    let fresh = reapply(&mut world, &mine, &aside);
    world.assert_current(&fresh);
    world.printed
}

/// A snapshot with two paths that differ only in case cannot be cloned whole
/// onto a filesystem that ignores case; the part without the pair can.
pub(super) fn a_path_collision_names_both_paths() -> Vec<String> {
    let mut world = World::with(
        "skill-collision",
        &[
            ("Upper.txt", "a"),
            ("upper.txt", "b"),
            ("docs/guide.md", "guide\n"),
        ],
    );
    let _filesystem = crate::workcopy::Forced::ignoring_case();
    let dest = world.dir("whole");
    let error = world.gw(&["clone", dest.to_str().unwrap()]).unwrap_err();
    assert!(
        matches!(&error, Error::PathCollision { first, second } if first == "Upper.txt" && second == "upper.txt"),
        "{error}"
    );
    assert!(!dest.exists(), "nothing was written");

    let narrow = world.clone_into("narrow", Some("docs"));
    assert_eq!(
        fs::read_to_string(narrow.join("docs/guide.md")).unwrap(),
        "guide\n"
    );
    assert_eq!(world.status(&narrow), "");
    world.printed
}

/// Nothing changed, so there is nothing to commit, and that is the end.
pub(super) fn nothing_to_commit_is_not_an_error_to_work_around() -> Vec<String> {
    let mut world = World::with("skill-nothing", FILES);
    let copy = world.clone_into("copy", None);
    write(&copy, "new.txt", "new\n");
    world.commit(&copy, "add a file").unwrap();
    let error = world.commit(&copy, "again").unwrap_err();
    assert!(matches!(error, Error::NothingToCommit), "{error}");
    world.assert_current(&copy);
    world.printed
}

/// A server that answers like the real one, but refuses the first landing with
/// `RefConflict`, as it does when a ref keeps moving.
fn refuses_one_landing(upstream: &str) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let upstream = upstream.trim_start_matches("http://").to_owned();
    let refused = Arc::new(AtomicBool::new(false));
    std::thread::spawn(move || {
        for client in listener.incoming() {
            let (upstream, refused) = (upstream.clone(), Arc::clone(&refused));
            std::thread::spawn(move || relay(&client.unwrap(), &upstream, &refused));
        }
    });
    format!("http://{address}")
}

/// Forwards one request to `upstream` and sends its answer back, unless it is
/// the first `POST /v1/land`.
fn relay(client: &TcpStream, upstream: &str, refused: &AtomicBool) {
    let mut reader = BufReader::new(client.try_clone().unwrap());
    let mut head = String::new();
    let mut length = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
            length = value.trim().parse::<usize>().unwrap();
        }
        let done = line == "\r\n";
        if !line.to_ascii_lowercase().starts_with("connection:") {
            head.push_str(&line);
        }
        if done {
            break;
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).unwrap();
    let mut client = client;
    if head.starts_with("POST /v1/land ") && !refused.swap(true, Ordering::SeqCst) {
        let json = r#"{"code":"RefConflict","message":"the ref moved while landing"}"#;
        write!(
            client,
            "HTTP/1.1 409 Conflict\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{json}",
            json.len()
        )
        .unwrap();
        return;
    }
    let mut upstream = TcpStream::connect(upstream).unwrap();
    let head = head.replacen("\r\n\r\n", "\r\nconnection: close\r\n\r\n", 1);
    upstream.write_all(head.as_bytes()).unwrap();
    upstream.write_all(&body).unwrap();
    let mut answer = Vec::new();
    upstream.read_to_end(&mut answer).unwrap();
    client.write_all(&answer).unwrap();
}

/// A landing that runs out of attempts fails with `RefConflict`, touching
/// nothing, and the same command succeeds when run again.
pub(super) fn a_lost_ref_race_is_retried() -> Vec<String> {
    let real = real_server();
    let mut world = World::empty("skill-ref-conflict", refuses_one_landing(&real));
    world.publish(FILES);
    let copy = world.clone_into("copy", None);
    write(&copy, "new.txt", "new\n");
    let before = tree(&copy);

    let error = world.commit(&copy, "add a file").unwrap_err();
    assert!(
        matches!(&error, Error::Server { code, .. } if code == "RefConflict"),
        "{error}"
    );
    assert_eq!(tree(&copy), before, "the working copy is untouched");

    world.commit(&copy, "add a file").unwrap();
    world.assert_current(&copy);
    world.printed
}

/// With the server down, `gw` says so and touches nothing; when it is back,
/// the same command works.
pub(super) fn an_unreachable_server_fails_without_touching_the_working_copy() -> Vec<String> {
    let mut world = World::with("skill-down", FILES);
    let copy = world.clone_into("copy", None);
    write(&copy, "new.txt", "new\n");
    let before = tree(&copy);
    // A working copy's remote is its `.gw/config`, set by the clone; point it at a server
    // that is not there, as a stopped server or a wrong remote would.
    let config = crate::remote::working_copy_config(&copy);
    let real = crate::remote::working_copy_remote(&copy).unwrap();
    crate::remote::write(&config, &unreachable_server()).unwrap();

    let error = world.update(&copy).unwrap_err();
    assert!(matches!(error, Error::Request { .. }), "{error}");
    assert_eq!(tree(&copy), before, "nothing was touched");

    crate::remote::write(&config, &real).unwrap();
    world.commit(&copy, "add a file").unwrap();
    world.assert_current(&copy);
    world.printed
}

/// Outside a working copy `gw` says so, and cloning makes one; a clone refuses a
/// directory that already has files.
pub(super) fn a_directory_that_is_not_a_working_copy_is_cloned() -> Vec<String> {
    let mut world = World::with("skill-not-a-copy", FILES);
    let elsewhere = world.dir("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    let error = world
        .gw(&["status", "--dir", elsewhere.to_str().unwrap()])
        .unwrap_err();
    assert!(matches!(error, Error::NotAWorkingCopy(_)), "{error}");

    write(&elsewhere, "mine.txt", "mine\n");
    let error = world
        .gw(&["clone", elsewhere.to_str().unwrap()])
        .unwrap_err();
    assert!(matches!(error, Error::AlreadyExists(_)), "{error}");
    assert_eq!(
        fs::read_to_string(elsewhere.join("mine.txt")).unwrap(),
        "mine\n"
    );

    let copy = world.clone_into("copy", None);
    world.assert_current(&copy);
    world.printed
}

/// A history imported from git, exported back out, and refused a second import
/// over history of its own.
pub(super) fn git_history_goes_in_and_comes_out() -> Vec<String> {
    use crate::git::fixture::Fixture;

    let mut source = Fixture::new("skill-git-source");
    source.write("a.txt", b"a\n");
    source.commit("first");
    source.tick();
    source.write("b.txt", b"b\n");
    source.commit("second");

    let mut world = World::bare("skill-git");
    let repo = source.dir().to_str().unwrap().to_owned();
    let out = world
        .gw(&["git", "import", &repo, "--ref", "main"])
        .unwrap();
    assert!(
        out.starts_with("imported 2 changesets from 2 commits into main"),
        "{out}"
    );
    let again = world
        .gw(&["git", "import", &repo, "--ref", "main"])
        .unwrap();
    assert!(again.contains("is up to date"), "{again}");

    let mirror = world.dir("mirror.git");
    let mirror_arg = mirror.to_str().unwrap().to_owned();
    let out = world.gw(&["git", "export", &mirror_arg, "--init"]).unwrap();
    assert!(out.starts_with("exported 2 changesets"), "{out}");
    let again = world.gw(&["git", "export", &mirror_arg]).unwrap();
    assert!(again.contains("is up to date"), "{again}");
    let tip = source.git(&["rev-parse", "main"]);
    let exported = std::process::Command::new("git")
        .arg("-C")
        .arg(&mirror)
        .args(["rev-parse", "graftwood/main"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(exported.stdout).unwrap().trim(),
        tip,
        "the same commit ids"
    );

    // A repository holds one root, so a native history cannot be imported over.
    let mut native = World::with("skill-git-native", FILES);
    let error = native.gw(&["git", "import", &repo]).unwrap_err();
    assert!(matches!(error, Error::RepositoryNotEmpty), "{error}");
    let mut printed = world.printed;
    printed.extend(native.printed);
    printed
}
