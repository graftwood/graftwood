//! Tests for writing objects through `git fast-import`, against repositories
//! the fixture builds with the real `git`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use super::{Content, NewCommit, Op, Parent, Writer, quote, update_ref};
use crate::Error;
use crate::git::fixture::Fixture;
use crate::test_support::scratch;

const ADA: &str = "Ada Author <ada@example.com> 1700000000 +0000";
const CY: &str = "Cy Committer <cy@example.com> 1700000060 -0330";

fn file<'a>(path: &'a str, bytes: &'a [u8]) -> Op<'a> {
    Op::Modify {
        mode: "100644",
        content: Content::Inline(bytes),
        path,
    }
}

fn commit<'a>(message: &'a [u8], parent: Option<Parent>, ops: &'a [Op<'a>]) -> NewCommit<'a> {
    NewCommit {
        author: ADA,
        committer: CY,
        encoding: None,
        message,
        parent,
        merged: &[],
        ops,
    }
}

/// Writes one commit and returns its id, with the writer finished.
fn write_one(repo: &Fixture, new: &NewCommit<'_>) -> String {
    let mut writer = Writer::open(repo.dir(), "test").unwrap();
    let mark = writer.commit(new).unwrap();
    let id = writer.id(mark).unwrap();
    writer.finish().unwrap();
    id
}

#[test]
fn a_commit_gets_the_id_git_would_compute() {
    let repo = Fixture::new("writer-id");
    let id = write_one(&repo, &commit(b"hello\n", None, &[file("a", b"a\n")]));
    let tree = repo.git(&["rev-parse", &format!("{id}^{{tree}}")]);
    let expected = format!("tree {tree}\nauthor {ADA}\ncommitter {CY}\n\nhello\n");
    assert_eq!(
        repo.git_bytes(&["cat-file", "commit", &id]),
        expected.as_bytes()
    );
    let by_hand = scratch("writer-id-by-hand").join("commit");
    std::fs::write(&by_hand, &expected).unwrap();
    let hashed = repo.git(&["hash-object", "-t", "commit", by_hand.to_str().unwrap()]);
    assert_eq!(id, hashed, "the id is the hash of exactly those bytes");
    assert_eq!(repo.git(&["show", &format!("{id}:a")]), "a");
}

#[test]
fn an_ident_is_written_verbatim() {
    let repo = Fixture::new("writer-ident");
    let id = write_one(
        &repo,
        &NewCommit {
            author: "A. U. Thor (x) <a@x.org> 1 -0330",
            committer: "Z <z@z> 2 +1245",
            ..commit(b"m", None, &[file("a", b"a")])
        },
    );
    let raw = String::from_utf8(repo.git_bytes(&["cat-file", "commit", &id])).unwrap();
    assert!(raw.contains("\nauthor A. U. Thor (x) <a@x.org> 1 -0330\n"));
    assert!(raw.contains("\ncommitter Z <z@z> 2 +1245\n"));
}

#[test]
fn a_message_and_encoding_are_kept_byte_for_byte() {
    let repo = Fixture::new("writer-message");
    let message = b"no newline\n\n  caf\xe9 tail";
    let id = write_one(
        &repo,
        &NewCommit {
            encoding: Some("ISO-8859-1"),
            ..commit(message, None, &[file("a", b"a")])
        },
    );
    let raw = repo.git_bytes(&["cat-file", "commit", &id]);
    assert!(raw.ends_with(message), "nothing is added to the message");
    assert!(String::from_utf8_lossy(&raw).contains("\nencoding ISO-8859-1\n"));
}

#[test]
fn a_commit_can_start_from_an_existing_commit() {
    let mut repo = Fixture::new("writer-from");
    repo.write("old", b"old");
    let base = repo.commit("base");
    let id = write_one(
        &repo,
        &commit(
            b"next",
            Some(Parent::Commit(base.clone())),
            &[file("new", b"new")],
        ),
    );
    assert_eq!(repo.git(&["rev-parse", &format!("{id}^")]), base);
    assert_eq!(repo.git(&["ls-tree", "-r", "--name-only", &id]), "new\nold");
}

#[test]
fn a_file_replaced_by_a_directory_and_back_in_two_commits() {
    let repo = Fixture::new("writer-swap");
    let mut writer = Writer::open(repo.dir(), "swap").unwrap();
    let one = writer
        .commit(&commit(b"1", None, &[file("a", b"file")]))
        .unwrap();
    let ops = [Op::Delete("a"), file("a/b", b"nested")];
    let two = writer
        .commit(&commit(b"2", Some(Parent::Mark(one)), &ops))
        .unwrap();
    let ops = [Op::Delete("a"), file("a", b"file again")];
    let three = writer
        .commit(&commit(b"3", Some(Parent::Mark(two)), &ops))
        .unwrap();
    let (two, three) = (writer.id(two).unwrap(), writer.id(three).unwrap());
    writer.finish().unwrap();
    assert_eq!(repo.git(&["ls-tree", "-r", "--name-only", &two]), "a/b");
    assert_eq!(repo.git(&["ls-tree", "-r", "--name-only", &three]), "a");
}

#[test]
fn deleteall_starts_from_an_empty_tree_and_modes_are_kept() {
    let mut repo = Fixture::new("writer-deleteall");
    repo.write("old", b"old");
    let base = repo.commit("base");
    let mut writer = Writer::open(repo.dir(), "all").unwrap();
    let blob = writer.blob(b"shared").unwrap();
    let ops = [
        Op::DeleteAll,
        Op::Modify {
            mode: "100755",
            content: Content::Blob(blob),
            path: "run",
        },
        Op::Modify {
            mode: "120000",
            content: Content::Inline(b"run"),
            path: "link",
        },
    ];
    let mark = writer
        .commit(&commit(b"m", Some(Parent::Commit(base)), &ops))
        .unwrap();
    let id = writer.id(mark).unwrap();
    writer.finish().unwrap();
    let listing = repo.git(&["ls-tree", "-r", &id]);
    assert!(listing.contains("120000 blob"), "{listing}");
    assert!(listing.contains("100755 blob"), "{listing}");
    assert!(!listing.contains("old"), "{listing}");
}

#[test]
fn two_commits_refer_to_each_other_by_mark() {
    let repo = Fixture::new("writer-marks");
    let mut writer = Writer::open(repo.dir(), "marks").unwrap();
    let one = writer
        .commit(&commit(b"1", None, &[file("a", b"1")]))
        .unwrap();
    let two = writer
        .commit(&commit(b"2", Some(Parent::Mark(one)), &[file("a", b"2")]))
        .unwrap();
    let (one, two) = (writer.id(one).unwrap(), writer.id(two).unwrap());
    writer.finish().unwrap();
    assert_eq!(repo.git(&["rev-parse", &format!("{two}^")]), one);
}

#[test]
fn a_merge_lists_its_further_parents() {
    let mut repo = Fixture::new("writer-merge");
    repo.write("a", b"a");
    let first = repo.commit("first");
    repo.tick();
    repo.write("b", b"b");
    let second = repo.commit("second");
    let id = write_one(
        &repo,
        &NewCommit {
            merged: &[Parent::Commit(first.clone())],
            ..commit(b"m", Some(Parent::Commit(second.clone())), &[])
        },
    );
    assert_eq!(
        repo.git(&["rev-list", "--parents", "-n1", &id]),
        format!("{id} {second} {first}")
    );
}

#[test]
fn sha256_repositories_work() {
    let repo = Fixture::init("writer-sha256", &["--object-format=sha256"]);
    let id = write_one(&repo, &commit(b"m", None, &[file("a", b"a")]));
    assert_eq!(id.len(), 64);
    assert_eq!(repo.git(&["show", &format!("{id}:a")]), "a");
}

#[test]
fn awkward_paths_are_written_as_they_are() {
    let repo = Fixture::new("writer-quote");
    let paths = [
        "with space",
        "quo\"te",
        "back\\slash",
        "new\nline",
        "café/ü",
    ];
    let ops: Vec<Op<'_>> = paths.iter().map(|path| file(path, b"x")).collect();
    let id = write_one(&repo, &commit(b"m", None, &ops));
    let listing = repo.git_bytes(&["ls-tree", "-r", "-z", "--name-only", &id]);
    let mut found: Vec<&[u8]> = listing
        .split(|byte| *byte == 0)
        .filter(|p| !p.is_empty())
        .collect();
    found.sort_unstable();
    let mut wanted: Vec<&[u8]> = paths.iter().map(|path| path.as_bytes()).collect();
    wanted.sort_unstable();
    assert_eq!(found, wanted);
    assert_eq!(quote("a\"b"), "\"a\\\"b\"");
}

#[test]
fn a_note_commit_extends_existing_notes() {
    let mut repo = Fixture::new("writer-notes");
    repo.write("a", b"a");
    let first = repo.commit("first");
    repo.tick();
    repo.write("a", b"b");
    let second = repo.commit("second");
    let mut writer = Writer::open(repo.dir(), "notes").unwrap();
    let one = writer
        .commit_on(
            "refs/graftwood/notes-scratch",
            &commit(
                b"notes",
                None,
                &[Op::Note {
                    commit: &Parent::Commit(first.clone()),
                    text: b"one\n",
                }],
            ),
        )
        .unwrap();
    let two = writer
        .commit_on(
            "refs/graftwood/notes-scratch",
            &commit(
                b"notes",
                Some(Parent::Mark(one)),
                &[Op::Note {
                    commit: &Parent::Commit(second.clone()),
                    text: b"two\n",
                }],
            ),
        )
        .unwrap();
    let id = writer.id(two).unwrap();
    writer.finish().unwrap();
    update_ref(repo.dir(), "refs/notes/graftwood", &id, None).unwrap();
    assert_eq!(
        repo.git(&["notes", "--ref=graftwood", "show", &first]),
        "one"
    );
    assert_eq!(
        repo.git(&["notes", "--ref=graftwood", "show", &second]),
        "two"
    );
}

#[test]
fn update_ref_is_a_compare_and_swap() {
    let mut repo = Fixture::new("writer-cas");
    repo.write("a", b"a");
    let one = repo.commit("one");
    repo.tick();
    let two = repo.commit("two");
    update_ref(repo.dir(), "refs/heads/out", &one, None).unwrap();
    let created_twice = update_ref(repo.dir(), "refs/heads/out", &two, None);
    assert!(matches!(created_twice, Err(Error::GitFailed { .. })));
    let stale = update_ref(repo.dir(), "refs/heads/out", &two, Some(&two));
    assert!(matches!(stale, Err(Error::GitFailed { .. })));
    update_ref(repo.dir(), "refs/heads/out", &two, Some(&one)).unwrap();
    assert_eq!(repo.git(&["rev-parse", "refs/heads/out"]), two);
}

#[test]
fn finishing_or_dropping_a_writer_leaves_no_scratch_reference() {
    let repo = Fixture::new("writer-scratch");
    let _ = write_one(&repo, &commit(b"m", None, &[file("a", b"a")]));
    assert_eq!(repo.git(&["for-each-ref"]), "");
    let mut writer = Writer::open(repo.dir(), "dropped").unwrap();
    let mark = writer
        .commit(&commit(b"m", None, &[file("a", b"a")]))
        .unwrap();
    let _ = writer.id(mark).unwrap();
    drop(writer);
    assert_eq!(repo.git(&["for-each-ref"]), "");
}

#[test]
fn a_stream_git_rejects_is_a_git_failed_error() {
    let repo = Fixture::new("writer-reject");
    let mut writer = Writer::open(repo.dir(), "bad").unwrap();
    let unknown = Parent::Commit("1".repeat(40));
    let mark = writer.commit(&commit(b"m", Some(unknown), &[])).unwrap();
    let error = writer.id(mark).unwrap_err();
    assert!(matches!(error, Error::GitFailed { .. }), "{error}");
    assert!(error.to_string().contains("fast-import"), "{error}");
    assert!(writer.finish().is_err());
}

#[test]
fn an_unknown_mark_is_a_git_failed_error() {
    let repo = Fixture::new("writer-unknown-mark");
    let mut writer = Writer::open(repo.dir(), "unknown").unwrap();
    let mark = writer.commit(&commit(b"m", None, &[])).unwrap();
    let mut other = Writer::open(repo.dir(), "other").unwrap();
    assert!(other.id(mark).is_err());
    assert!(writer.id(mark).is_ok());
}

#[test]
fn a_directory_that_is_not_a_repository_is_a_git_failed_error() {
    let dir = scratch("writer-not-a-repo");
    assert!(matches!(
        Writer::open(&dir, "x"),
        Err(Error::GitFailed { .. })
    ));
}

#[test]
fn a_blob_larger_than_the_queue_is_sent_before_its_commit() {
    let repo = Fixture::new("writer-large");
    let big = vec![b'x'; 3 << 20];
    let mut writer = Writer::open(repo.dir(), "large").unwrap();
    let blob = writer.blob(&big).unwrap();
    let op = Op::Modify {
        mode: "100644",
        content: Content::Blob(blob),
        path: "big",
    };
    let mark = writer.commit(&commit(b"m", None, &[op])).unwrap();
    let id = writer.id(mark).unwrap();
    writer.finish().unwrap();
    assert_eq!(
        repo.git_bytes(&["cat-file", "blob", &format!("{id}:big")]),
        big
    );
}

#[test]
fn writing_to_a_child_that_has_stopped_is_a_git_failed_error() {
    let repo = Fixture::new("writer-stopped");
    let mut writer = Writer::open(repo.dir(), "stopped").unwrap();
    let unknown = Parent::Commit("1".repeat(40));
    let mark = writer.commit(&commit(b"m", Some(unknown), &[])).unwrap();
    assert!(writer.id(mark).is_err(), "git rejects the stream and exits");
    let big = vec![b'x'; 2 << 20];
    let error = writer.blob(&big).unwrap_err();
    assert!(error.to_string().contains("write failed"), "{error}");
}
