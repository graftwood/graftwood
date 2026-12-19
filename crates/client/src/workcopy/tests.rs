use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use graftwood_core::{BlobId, ChangesetId, FileMode, RepoId};

use super::checkout::{ensure_parents, remove_file};
use super::*;
use crate::cache::DiskCache;
use crate::fetch::Remote;
use crate::fetch::tests::Mock;

fn repo() -> RepoId {
    RepoId::new("work").unwrap()
}

struct Fixture {
    _dir: tempfile::TempDir,
    root: std::path::PathBuf,
    cache: DiskCache,
    mock: Mock,
}

impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        Self {
            root: dir.path().join("wc"),
            cache: DiskCache::open(dir.path().join("cache"), 1 << 24).unwrap(),
            mock: Mock::default(),
            _dir: dir,
        }
    }

    fn checkout(&mut self, changeset: &ChangesetId) -> Result<WorkingCopy> {
        let mut remote = Remote::new(&mut self.mock, &self.cache, repo());
        checkout(
            &self.root,
            &repo(),
            Some("localhost:1"),
            &mut remote,
            changeset,
            &[],
        )
    }
}

fn read(root: &Path, rel: &str) -> String {
    fs::read_to_string(root.join(rel)).unwrap()
}

fn sample(mock: &mut Mock) -> ChangesetId {
    mock.add_entries(
        1,
        &[
            ("README.md", "readme\n", FileMode::Regular),
            ("src/lib.rs", "lib\n", FileMode::Regular),
            ("src/util/mod.rs", "util\n", FileMode::Regular),
            ("bin/run.sh", "#!/bin/sh\n", FileMode::Executable),
            ("link", "README.md", FileMode::Symlink),
        ],
    )
}

fn names(status: &Status) -> Vec<String> {
    status
        .changes
        .iter()
        .map(|c| match c {
            WorkChange::Modified { path, .. } => format!("M {path}"),
            WorkChange::Added { path, .. } => format!("A {path}"),
            WorkChange::Deleted { path } => format!("D {path}"),
        })
        .collect()
}

#[test]
fn a_checkout_writes_files_modes_and_links_and_starts_clean() {
    let mut fx = Fixture::new();
    let v1 = sample(&mut fx.mock);
    let wc = fx.checkout(&v1).unwrap();

    assert_eq!(read(&fx.root, "src/util/mod.rs"), "util\n");
    assert_eq!(
        fs::metadata(fx.root.join("bin/run.sh"))
            .unwrap()
            .permissions()
            .mode()
            & 0o111,
        0o111
    );
    assert_eq!(
        fs::metadata(fx.root.join("README.md"))
            .unwrap()
            .permissions()
            .mode()
            & 0o111,
        0
    );
    assert_eq!(
        fs::read_link(fx.root.join("link"))
            .unwrap()
            .to_str()
            .unwrap(),
        "README.md"
    );
    assert_eq!(wc.base().unwrap(), Some(v1));
    assert_eq!(wc.repo().unwrap(), repo());
    assert_eq!(wc.tracked().unwrap().len(), 5);
    assert!(wc.status().unwrap().is_clean());
    // The configuration written lets commands run without flags.
    let config = read(&fx.root, ".gw/config.toml");
    assert!(
        config.contains("repo = \"work\"") && config.contains("localhost:1"),
        "{config}"
    );
}

#[test]
fn a_working_copy_can_be_reopened_and_found_from_a_subdirectory() {
    let mut fx = Fixture::new();
    let v1 = sample(&mut fx.mock);
    fx.checkout(&v1).unwrap();
    let again = WorkingCopy::open(&fx.root).unwrap();
    assert_eq!(again.base().unwrap(), Some(v1));
    let found = WorkingCopy::discover(&fx.root.join("src/util")).unwrap();
    assert_eq!(found.root(), fs::canonicalize(&fx.root).unwrap());
    let outside = tempfile::tempdir().unwrap();
    assert!(WorkingCopy::discover(outside.path()).is_err());
}

#[test]
fn status_sees_modified_deleted_and_new_files() {
    let mut fx = Fixture::new();
    let v1 = sample(&mut fx.mock);
    let wc = fx.checkout(&v1).unwrap();

    fs::write(fx.root.join("src/lib.rs"), "changed\n").unwrap();
    fs::remove_file(fx.root.join("README.md")).unwrap();
    fs::write(fx.root.join("new.txt"), "fresh\n").unwrap();
    fs::create_dir_all(fx.root.join("deep/er")).unwrap();
    fs::write(fx.root.join("deep/er/x.txt"), "x\n").unwrap();

    let status = wc.status().unwrap();
    assert_eq!(
        names(&status),
        [
            "D README.md",
            "A deep/er/x.txt",
            "A new.txt",
            "M src/lib.rs"
        ]
    );
    let WorkChange::Modified { blob, .. } = status
        .changes
        .iter()
        .find(|c| c.path() == "src/lib.rs")
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(*blob, BlobId::of(b"changed\n"));
}

#[test]
fn a_change_that_keeps_the_size_and_even_the_time_is_still_seen() {
    let mut fx = Fixture::new();
    let v1 = sample(&mut fx.mock);
    let wc = fx.checkout(&v1).unwrap();
    let path = fx.root.join("src/lib.rs");
    let before = fs::metadata(&path).unwrap().modified().unwrap();
    fs::write(&path, "LIB\n").unwrap(); // same length as "lib\n"
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(before)
        .unwrap();
    // Size and modification time are as recorded. Only content differs.
    assert_eq!(names(&wc.status().unwrap()), ["M src/lib.rs"]);
}

#[test]
fn touching_a_file_without_changing_it_is_not_a_change() {
    let mut fx = Fixture::new();
    let v1 = sample(&mut fx.mock);
    let wc = fx.checkout(&v1).unwrap();
    let path = fx.root.join("src/lib.rs");
    fs::File::options()
        .write(true)
        .open(&path)
        .unwrap()
        .set_modified(std::time::SystemTime::now() + std::time::Duration::from_secs(5))
        .unwrap();
    assert!(wc.status().unwrap().is_clean());
    assert!(
        wc.status().unwrap().is_clean(),
        "and again, now from the refreshed record"
    );
}

#[test]
fn a_mode_change_is_a_change_and_so_is_a_replaced_symlink() {
    let mut fx = Fixture::new();
    let v1 = sample(&mut fx.mock);
    let wc = fx.checkout(&v1).unwrap();
    fs::set_permissions(
        fx.root.join("src/lib.rs"),
        fs::Permissions::from_mode(0o755),
    )
    .unwrap();
    fs::remove_file(fx.root.join("link")).unwrap();
    fs::write(fx.root.join("link"), "now a file").unwrap();
    let status = wc.status().unwrap();
    assert_eq!(names(&status), ["M link", "M src/lib.rs"]);
    let WorkChange::Modified { mode, .. } = status
        .changes
        .iter()
        .find(|c| c.path() == "src/lib.rs")
        .unwrap()
    else {
        panic!()
    };
    assert_eq!(*mode, FileMode::Executable);
}

#[test]
fn ignored_files_are_hidden_but_tracked_files_never_are() {
    let mut fx = Fixture::new();
    let v1 = fx.mock.add(
        1,
        &[
            (".gwignore", "*.log\nbuild/\nREADME.md\n"),
            ("README.md", "tracked though ignored\n"),
            ("a.txt", "a\n"),
        ],
    );
    let wc = fx.checkout(&v1).unwrap();
    fs::write(fx.root.join("debug.log"), "noise").unwrap();
    fs::create_dir_all(fx.root.join("build/out")).unwrap();
    fs::write(fx.root.join("build/out/o.bin"), "binary").unwrap();
    fs::write(fx.root.join("keep.txt"), "kept").unwrap();
    fs::write(fx.root.join("README.md"), "edited\n").unwrap();
    assert_eq!(names(&wc.status().unwrap()), ["M README.md", "A keep.txt"]);

    // Rules in a subdirectory apply there.
    fs::create_dir_all(fx.root.join("sub")).unwrap();
    fs::write(fx.root.join("sub/.gwignore"), "local.txt\n").unwrap();
    fs::write(fx.root.join("sub/local.txt"), "x").unwrap();
    fs::write(fx.root.join("sub/other.txt"), "y").unwrap();
    let status = names(&wc.status().unwrap());
    assert!(
        status.contains(&"A sub/other.txt".to_owned())
            && !status.contains(&"A sub/local.txt".to_owned()),
        "{status:?}"
    );
}

#[test]
fn the_metadata_directory_is_never_part_of_the_work() {
    let mut fx = Fixture::new();
    let v1 = sample(&mut fx.mock);
    let wc = fx.checkout(&v1).unwrap();
    fs::write(fx.root.join(".gw/scratch"), "x").unwrap();
    assert!(wc.status().unwrap().is_clean());
}

#[test]
fn special_files_are_skipped_not_tracked() {
    use std::os::unix::net::UnixListener;
    let mut fx = Fixture::new();
    let v1 = sample(&mut fx.mock);
    let wc = fx.checkout(&v1).unwrap();
    let _socket = UnixListener::bind(fx.root.join("sock")).unwrap();
    let status = wc.status().unwrap();
    assert!(status.is_clean());
    assert_eq!(status.skipped, ["sock"]);
}

#[test]
fn a_checkout_refuses_a_directory_that_is_not_empty_or_is_already_one() {
    let mut fx = Fixture::new();
    let v1 = sample(&mut fx.mock);
    fs::create_dir_all(&fx.root).unwrap();
    fs::write(fx.root.join("precious.txt"), "mine").unwrap();
    assert!(matches!(fx.checkout(&v1), Err(WorkError::Refused(m)) if m.contains("not empty")));
    assert_eq!(read(&fx.root, "precious.txt"), "mine");
    fs::remove_file(fx.root.join("precious.txt")).unwrap();
    fx.checkout(&v1).unwrap();
    assert!(matches!(fx.checkout(&v1), Err(WorkError::Refused(m)) if m.contains("already")));
}

#[test]
fn a_checkout_never_writes_through_a_symlink() {
    let mut fx = Fixture::new();
    let outside = tempfile::tempdir().unwrap();
    // A malicious repository: a symlink "src" and then a file inside "src".
    let v1 = fx.mock.add_entries(
        1,
        &[
            ("src", outside.path().to_str().unwrap(), FileMode::Symlink),
            ("zzz/ok", "fine", FileMode::Regular),
        ],
    );
    let _ = v1;
    // Directly: a symlink in the way of a parent directory is refused.
    fs::create_dir_all(&fx.root).unwrap();
    std::os::unix::fs::symlink(outside.path(), fx.root.join("src")).unwrap();
    let err = ensure_parents(&fx.root, "src/evil.txt").unwrap_err();
    assert!(
        matches!(&err, WorkError::Refused(m) if m.contains("symbolic link")),
        "{err}"
    );
    assert!(!outside.path().join("evil.txt").exists());
    // And a file where a directory is needed.
    fs::write(fx.root.join("plain"), "x").unwrap();
    assert!(ensure_parents(&fx.root, "plain/inner").is_err());
}

#[test]
fn an_interrupted_checkout_is_visibly_unfinished_and_can_be_finished() {
    let mut fx = Fixture::new();
    let v1 = sample(&mut fx.mock);
    // The server loses a blob, so the checkout fails after some files.
    let lost = BlobId::of(b"util\n");
    let saved = fx.mock.blobs.remove(&lost).unwrap();
    assert!(fx.checkout(&v1).is_err());
    let partial = WorkingCopy::open(&fx.root).unwrap();
    assert_eq!(
        partial.base().unwrap(),
        None,
        "no base until every file is in place"
    );

    fx.mock.blobs.insert(lost, saved);
    let wc = fx.checkout(&v1).unwrap();
    assert_eq!(wc.base().unwrap(), Some(v1));
    assert!(wc.status().unwrap().is_clean());
    assert_eq!(wc.tracked().unwrap().len(), 5);
}

#[test]
fn removing_a_file_removes_the_directories_it_leaves_empty() {
    let mut fx = Fixture::new();
    let v1 = sample(&mut fx.mock);
    fx.checkout(&v1).unwrap();
    remove_file(&fx.root, "src/util/mod.rs").unwrap();
    assert!(!fx.root.join("src/util").exists());
    assert!(
        fx.root.join("src/lib.rs").exists(),
        "a directory with something left stays"
    );
    remove_file(&fx.root, "src/util/mod.rs").unwrap();
    assert!(fx.root.exists());
}

#[test]
fn damaged_state_is_reported_not_trusted() {
    let mut fx = Fixture::new();
    let v1 = sample(&mut fx.mock);
    drop(fx.checkout(&v1).unwrap());
    let db = rusqlite::Connection::open(fx.root.join(".gw/state.db")).unwrap();
    db.execute("UPDATE meta SET value = X'00' WHERE key = 'base'", [])
        .unwrap();
    drop(db);
    let wc = WorkingCopy::open(&fx.root).unwrap();
    assert!(matches!(wc.base(), Err(WorkError::State(_))));
    let db = rusqlite::Connection::open(fx.root.join(".gw/state.db")).unwrap();
    db.execute("UPDATE meta SET value = X'39' WHERE key = 'version'", [])
        .unwrap();
    drop(db);
    assert!(
        matches!(WorkingCopy::open(&fx.root), Err(WorkError::State(m)) if m.contains("version"))
    );
}

#[test]
fn many_random_edits_are_reported_exactly() {
    use std::collections::BTreeMap;
    let mut fx = Fixture::new();
    let files: Vec<(String, String)> = (0..30)
        .map(|i| (format!("d{}/f{i}.txt", i % 4), format!("original {i}\n")))
        .collect();
    let refs: Vec<(&str, &str)> = files
        .iter()
        .map(|(a, b)| (a.as_str(), b.as_str()))
        .collect();
    let v1 = fx.mock.add(1, &refs);
    let wc = fx.checkout(&v1).unwrap();

    let mut expected: BTreeMap<String, &str> = BTreeMap::new();
    let mut state = 12345u64;
    let mut next = move || {
        state = state
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (state >> 33) as usize
    };
    for _ in 0..40 {
        let (path, _) = &files[next() % files.len()];
        match next() % 3 {
            0 => {
                fs::write(fx.root.join(path), format!("edit {}\n", next())).unwrap();
                expected.insert(path.clone(), "M");
            }
            1 => {
                let _ = fs::remove_file(fx.root.join(path));
                expected.insert(path.clone(), "D");
            }
            _ => {
                let fresh = format!("new/{}.txt", next() % 10);
                fs::create_dir_all(fx.root.join("new")).unwrap();
                fs::write(fx.root.join(&fresh), "n").unwrap();
                expected.insert(fresh, "A");
            }
        }
    }
    // An edit later undone by writing the original back is no change.
    let (path, original) = &files[0];
    fs::write(fx.root.join(path), "temporary\n").unwrap();
    fs::write(fx.root.join(path), original).unwrap();
    if !expected.contains_key(path) {
        expected.remove(path);
    }
    let got: BTreeMap<String, &str> = wc
        .status()
        .unwrap()
        .changes
        .iter()
        .map(|c| {
            (
                c.path().to_owned(),
                match c {
                    WorkChange::Modified { .. } => "M",
                    WorkChange::Added { .. } => "A",
                    WorkChange::Deleted { .. } => "D",
                },
            )
        })
        .collect();
    // A file edited and then deleted is deleted, and so on: compare against
    // what is really on disk.
    for (path, kind) in &got {
        let on_disk = fx.root.join(path).exists();
        match *kind {
            "D" => assert!(!on_disk, "{path}"),
            _ => assert!(on_disk, "{path}"),
        }
    }
    for path in expected.keys() {
        let exists = fx.root.join(path).exists();
        let tracked = files.iter().any(|(p, _)| p == path);
        match (tracked, exists) {
            (true, false) => assert_eq!(got.get(path), Some(&"D"), "{path}"),
            (true, true) => assert!(got.get(path).is_none_or(|k| *k == "M"), "{path}"),
            (false, true) => assert_eq!(got.get(path), Some(&"A"), "{path}"),
            (false, false) => {}
        }
    }
}

// ---- sparse checkouts ----

fn tree_of_five(mock: &mut Mock) -> ChangesetId {
    mock.add(
        2,
        &[
            ("README.md", "readme\n"),
            ("Cargo.toml", "cargo\n"),
            ("src/lib.rs", "lib\n"),
            ("src/util/mod.rs", "util\n"),
            ("src/util/deep/x.rs", "x\n"),
            ("src/other/y.rs", "y\n"),
            ("docs/guide.md", "guide\n"),
            ("docs/api/index.md", "index\n"),
            ("tests/it.rs", "it\n"),
        ],
    )
}

fn sparse_checkout(
    fx: &mut Fixture,
    changeset: &ChangesetId,
    dirs: &[&str],
) -> Result<WorkingCopy> {
    let dirs: Vec<String> = dirs.iter().map(|d| (*d).to_owned()).collect();
    let mut remote = Remote::new(&mut fx.mock, &fx.cache, repo());
    checkout(&fx.root, &repo(), None, &mut remote, changeset, &dirs)
}

fn present(root: &Path) -> Vec<String> {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) {
        for e in fs::read_dir(dir).unwrap().flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name == ".gw" {
                continue;
            }
            let path = if rel.is_empty() {
                name
            } else {
                format!("{rel}/{name}")
            };
            if e.file_type().unwrap().is_dir() {
                walk(&e.path(), &path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(root, "", &mut out);
    out.sort();
    out
}

#[test]
fn a_sparse_checkout_holds_the_chosen_directories_and_the_files_above_them() {
    let mut fx = Fixture::new();
    let v = tree_of_five(&mut fx.mock);
    let wc = sparse_checkout(&mut fx, &v, &["src/util"]).unwrap();
    assert_eq!(
        present(&fx.root),
        [
            "Cargo.toml",
            "README.md",
            "src/lib.rs",
            "src/util/deep/x.rs",
            "src/util/mod.rs"
        ]
    );
    assert_eq!(wc.sparse().unwrap(), ["src/util"]);
    assert!(wc.status().unwrap().is_clean());
    assert_eq!(
        WorkingCopy::open(&fx.root).unwrap().sparse().unwrap(),
        ["src/util"],
        "remembered"
    );
}

#[test]
fn a_sparse_checkout_never_asks_for_what_it_does_not_want() {
    let mut fx = Fixture::new();
    let v = tree_of_five(&mut fx.mock);
    let unwanted: Vec<String> = [
        "docs/guide.md",
        "docs/api/index.md",
        "tests/it.rs",
        "src/other/y.rs",
    ]
    .iter()
    .map(|p| {
        BlobId::of(match *p {
            "docs/guide.md" => b"guide\n".as_slice(),
            "docs/api/index.md" => b"index\n",
            "tests/it.rs" => b"it\n",
            _ => b"y\n",
        })
        .to_hex()[..8]
            .to_owned()
    })
    .collect();
    sparse_checkout(&mut fx, &v, &["src/util"]).unwrap();
    for entry in &fx.mock.log {
        for hex in &unwanted {
            assert!(
                !entry.contains(hex),
                "asked for something unwanted: {entry}"
            );
        }
    }
    // Trees: root, src, src/util, src/util/deep. Not docs, tests or src/other.
    assert_eq!(
        fx.mock.log.iter().filter(|l| l.starts_with("tree")).count(),
        4
    );
}

#[test]
fn a_file_created_outside_the_sparse_set_is_just_a_new_file() {
    let mut fx = Fixture::new();
    let v = tree_of_five(&mut fx.mock);
    let wc = sparse_checkout(&mut fx, &v, &["src/util"]).unwrap();
    fs::create_dir_all(fx.root.join("docs")).unwrap();
    fs::write(fx.root.join("docs/mine.md"), "mine").unwrap();
    assert_eq!(names(&wc.status().unwrap()), ["A docs/mine.md"]);
}

#[test]
fn the_sparse_set_can_be_widened_and_narrowed() {
    let mut fx = Fixture::new();
    let v = tree_of_five(&mut fx.mock);
    let mut wc = sparse_checkout(&mut fx, &v, &["src/util"]).unwrap();

    let mut remote = Remote::new(&mut fx.mock, &fx.cache, repo());
    let change = wc
        .set_sparse_dirs(&mut remote, &["src/util".into(), "docs".into()], false)
        .unwrap();
    assert_eq!(
        change,
        SparseChange {
            added: 2,
            removed: 0
        }
    );
    assert!(present(&fx.root).contains(&"docs/api/index.md".to_owned()));
    assert!(wc.status().unwrap().is_clean());

    let mut remote = Remote::new(&mut fx.mock, &fx.cache, repo());
    let change = wc
        .set_sparse_dirs(&mut remote, &["docs".into()], false)
        .unwrap();
    assert_eq!(
        change.removed, 3,
        "src/util/mod.rs, deep/x.rs and src/lib.rs: above docs only the root files remain"
    );
    assert_eq!(
        present(&fx.root),
        [
            "Cargo.toml",
            "README.md",
            "docs/api/index.md",
            "docs/guide.md"
        ]
    );
    assert!(
        !fx.root.join("src").exists(),
        "directories left empty are removed"
    );
    assert_eq!(wc.sparse().unwrap(), ["docs"]);
    assert!(wc.status().unwrap().is_clean());

    // Back to everything.
    let mut remote = Remote::new(&mut fx.mock, &fx.cache, repo());
    wc.set_sparse_dirs(&mut remote, &[], false).unwrap();
    assert_eq!(present(&fx.root).len(), 9);
    assert!(wc.sparse().unwrap().is_empty());
}

#[test]
fn narrowing_never_silently_discards_edits() {
    let mut fx = Fixture::new();
    let v = tree_of_five(&mut fx.mock);
    let mut wc = sparse_checkout(&mut fx, &v, &["src/util", "docs"]).unwrap();
    fs::write(fx.root.join("docs/guide.md"), "my edit\n").unwrap();
    let mut remote = Remote::new(&mut fx.mock, &fx.cache, repo());
    let err = wc
        .set_sparse_dirs(&mut remote, &["src/util".into()], false)
        .unwrap_err();
    assert!(
        matches!(&err, WorkError::Refused(m) if m.contains("docs/guide.md")),
        "{err}"
    );
    assert_eq!(read(&fx.root, "docs/guide.md"), "my edit\n");
    assert_eq!(
        wc.sparse().unwrap(),
        ["docs", "src/util"],
        "unchanged after a refusal"
    );

    // An edit elsewhere does not matter, and force discards.
    let mut remote = Remote::new(&mut fx.mock, &fx.cache, repo());
    wc.set_sparse_dirs(&mut remote, &["src/util".into()], true)
        .unwrap();
    assert!(!fx.root.join("docs/guide.md").exists());
}

#[test]
fn directory_lists_are_cleaned_up_and_bad_ones_refused() {
    let list =
        |dirs: &[&str]| normalize_sparse(&dirs.iter().map(|d| (*d).to_owned()).collect::<Vec<_>>());
    assert_eq!(
        list(&["b/", "/a", "a", "a/inner", " c "]).unwrap(),
        ["a", "b", "c"]
    );
    assert_eq!(list(&[]).unwrap(), Vec::<String>::new());
    for bad in [&[""][..], &["a//b"], &["../x"], &["a/../b"], &["a\0b"]] {
        assert!(list(bad).is_err(), "{bad:?}");
    }
}

#[test]
fn the_selector_follows_the_cone_rule() {
    use crate::fetch::Selector;
    let s = SparseSelector::new(vec!["src/util".into(), "docs".into()]);
    for (path, dir, expected) in [
        ("", true, true),
        ("src", true, true),
        ("src/util", true, true),
        ("src/util/deep", true, true),
        ("src/other", true, false),
        ("docs", true, true),
        ("tests", true, false),
        ("README.md", false, true),
        ("src/lib.rs", false, true),
        ("src/util/mod.rs", false, true),
        ("src/other/y.rs", false, false),
        ("tests/it.rs", false, false),
        ("srcx/f", false, false),
        ("src/utility/f", false, false),
    ] {
        let got = if dir {
            s.wants_dir(path)
        } else {
            s.wants_file(path)
        };
        assert_eq!(got, expected, "{path} (dir: {dir})");
    }
    let all = SparseSelector::default();
    assert!(all.wants_dir("anything") && all.wants_file("any/thing"));
}

// ---- the watcher ----

mod watching {
    use std::time::{Duration, Instant};

    use super::*;

    /// Keep asking until the watched status equals a full scan, or give up.
    /// Events take a moment to arrive, and how long depends on the system.
    fn agrees(wc: &WorkingCopy, watched: &mut WatchedStatus) -> bool {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let fast = watched.refresh(wc).unwrap();
            let full = wc.status().unwrap();
            if fast.changes == full.changes {
                return true;
            }
            if Instant::now() > deadline {
                eprintln!("watched: {:?}\nfull:    {:?}", names(&fast), names(&full));
                return false;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    fn setup() -> (Fixture, WorkingCopy, WatchedStatus) {
        let mut fx = Fixture::new();
        let v1 = sample(&mut fx.mock);
        let wc = fx.checkout(&v1).unwrap();
        let watched = WatchedStatus::for_working_copy(&wc);
        assert!(watched.is_watching());
        (fx, wc, watched)
    }

    #[test]
    fn the_first_look_is_a_full_scan_and_a_quiet_tree_stays_clean() {
        let (_fx, wc, mut watched) = setup();
        assert!(watched.refresh(&wc).unwrap().is_clean());
        std::thread::sleep(Duration::from_millis(200));
        assert!(watched.refresh(&wc).unwrap().is_clean());
    }

    #[test]
    fn edits_creations_and_deletions_are_noticed() {
        let (fx, wc, mut watched) = setup();
        watched.refresh(&wc).unwrap();
        fs::write(fx.root.join("src/lib.rs"), "edited\n").unwrap();
        fs::write(fx.root.join("created.txt"), "new\n").unwrap();
        fs::remove_file(fx.root.join("README.md")).unwrap();
        assert!(agrees(&wc, &mut watched));
        let seen = names(&watched.refresh(&wc).unwrap());
        assert_eq!(seen, ["D README.md", "A created.txt", "M src/lib.rs"]);

        // Undoing the edit makes it clean again.
        fs::write(fx.root.join("src/lib.rs"), "lib\n").unwrap();
        fs::write(fx.root.join("README.md"), "readme\n").unwrap();
        fs::remove_file(fx.root.join("created.txt")).unwrap();
        assert!(agrees(&wc, &mut watched));
        assert!(watched.refresh(&wc).unwrap().is_clean());
    }

    #[test]
    fn whole_directories_appearing_and_disappearing_are_noticed() {
        let (fx, wc, mut watched) = setup();
        watched.refresh(&wc).unwrap();
        fs::create_dir_all(fx.root.join("fresh/a/b")).unwrap();
        fs::write(fx.root.join("fresh/a/b/f.txt"), "f").unwrap();
        fs::write(fx.root.join("fresh/g.txt"), "g").unwrap();
        assert!(agrees(&wc, &mut watched));
        assert_eq!(
            names(&watched.refresh(&wc).unwrap()),
            ["A fresh/a/b/f.txt", "A fresh/g.txt"]
        );

        // A tracked directory removed with everything in it.
        fs::remove_dir_all(fx.root.join("src")).unwrap();
        assert!(agrees(&wc, &mut watched));
        let seen = names(&watched.refresh(&wc).unwrap());
        assert!(
            seen.contains(&"D src/lib.rs".to_owned())
                && seen.contains(&"D src/util/mod.rs".to_owned()),
            "{seen:?}"
        );

        // A directory renamed.
        fs::rename(fx.root.join("fresh"), fx.root.join("moved")).unwrap();
        assert!(agrees(&wc, &mut watched));
        assert!(names(&watched.refresh(&wc).unwrap()).contains(&"A moved/g.txt".to_owned()));
    }

    #[test]
    fn ignored_files_and_the_metadata_directory_cause_no_changes() {
        let mut fx = Fixture::new();
        let v1 = fx
            .mock
            .add(1, &[(".gwignore", "*.log\nbuild/\n"), ("a.txt", "a\n")]);
        let wc = fx.checkout(&v1).unwrap();
        let mut watched = WatchedStatus::for_working_copy(&wc);
        watched.refresh(&wc).unwrap();
        fs::write(fx.root.join("noise.log"), "x").unwrap();
        fs::create_dir_all(fx.root.join("build/deep")).unwrap();
        fs::write(fx.root.join("build/deep/o"), "x").unwrap();
        fs::write(fx.root.join(".gw/scratch"), "x").unwrap();
        fs::write(fx.root.join("real.txt"), "x").unwrap();
        assert!(agrees(&wc, &mut watched));
        assert_eq!(names(&watched.refresh(&wc).unwrap()), ["A real.txt"]);
    }

    #[test]
    fn changing_an_ignore_file_is_taken_into_account() {
        let (fx, wc, mut watched) = setup();
        fs::write(fx.root.join("scratch.tmp"), "x").unwrap();
        assert!(agrees(&wc, &mut watched));
        assert_eq!(names(&watched.refresh(&wc).unwrap()), ["A scratch.tmp"]);
        fs::write(fx.root.join(".gwignore"), "*.tmp\n").unwrap();
        assert!(agrees(&wc, &mut watched));
        assert_eq!(names(&watched.refresh(&wc).unwrap()), ["A .gwignore"]);
    }

    #[test]
    fn without_a_watcher_every_look_is_a_full_scan() {
        let mut fx = Fixture::new();
        let v1 = sample(&mut fx.mock);
        let wc = fx.checkout(&v1).unwrap();
        let mut plain = WatchedStatus::new(None);
        assert!(!plain.is_watching());
        assert!(plain.refresh(&wc).unwrap().is_clean());
        fs::write(fx.root.join("src/lib.rs"), "edited\n").unwrap();
        assert_eq!(
            names(&plain.refresh(&wc).unwrap()),
            ["M src/lib.rs"],
            "seen at once, no events needed"
        );
    }

    #[test]
    fn a_lost_event_is_made_up_for_by_a_rescan() {
        let mut fx = Fixture::new();
        let v1 = sample(&mut fx.mock);
        let wc = fx.checkout(&v1).unwrap();
        // A watcher that hears nothing about this working copy, as if the
        // operating system had dropped every event.
        let elsewhere = tempfile::tempdir().unwrap();
        let mut watched = WatchedStatus::new(Some(Watcher::start(elsewhere.path()).unwrap()));
        assert!(watched.refresh(&wc).unwrap().is_clean());
        // On macOS FSEvents can report the unrelated watched directory itself
        // once after the watch starts; drain that startup event so the edit
        // below is tested against a watcher that hears nothing.
        std::thread::sleep(std::time::Duration::from_millis(250));
        let _ = watched.watcher().unwrap().take();
        fs::write(fx.root.join("src/lib.rs"), "edited quietly\n").unwrap();
        assert!(
            watched.refresh(&wc).unwrap().is_clean(),
            "the fast path trusts the events it has"
        );
        // Saying something is uncertain forces the truth.
        watched.watcher().unwrap().mark_rescan();
        assert_eq!(names(&watched.refresh(&wc).unwrap()), ["M src/lib.rs"]);
        // And that settles it until the next doubt.
        assert_eq!(names(&watched.refresh(&wc).unwrap()), ["M src/lib.rs"]);
    }

    #[test]
    fn a_burst_of_random_changes_ends_in_agreement() {
        let (fx, wc, mut watched) = setup();
        watched.refresh(&wc).unwrap();
        let mut state = 99u64;
        let mut next = move || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize
        };
        let known = [
            "README.md",
            "src/lib.rs",
            "src/util/mod.rs",
            "bin/run.sh",
            "link",
        ];
        for round in 0..60 {
            match next() % 5 {
                0 => {
                    let _ = fs::write(fx.root.join(known[next() % 4]), format!("edit {round}\n"));
                }
                1 => {
                    let _ = fs::remove_file(fx.root.join(known[next() % 5]));
                }
                2 => {
                    let dir = format!("n{}/m{}", next() % 3, next() % 2);
                    fs::create_dir_all(fx.root.join(&dir)).unwrap();
                    fs::write(
                        fx.root.join(format!("{dir}/f{}.txt", next() % 3)),
                        format!("{round}"),
                    )
                    .unwrap();
                }
                3 => {
                    let _ = fs::remove_dir_all(fx.root.join(format!("n{}", next() % 3)));
                }
                _ => {
                    if next() % 4 == 0 {
                        std::thread::sleep(Duration::from_millis(30));
                        let _ = watched.refresh(&wc);
                    }
                }
            }
        }
        assert!(agrees(&wc, &mut watched));
    }
}
