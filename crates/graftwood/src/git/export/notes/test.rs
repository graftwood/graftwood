//! Tests for the commit-to-changeset notes: their text form, reading the
//! tip's note, and adding notes to a reference that already has some.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use graftwood_core::{ObjectId, ObjectKind, object_id};

use super::{NOTES_REF, Note, escape, escape_key, read, unescape, write};
use crate::Error;
use crate::git::Reader;
use crate::git::fixture::Fixture;
use crate::git::writer::{Parent, Writer, update_ref};

fn id(n: u8) -> ObjectId {
    object_id(ObjectKind::Changeset, &[n])
}

fn note(n: u8, entries: &[(&str, &str)]) -> Note {
    Note {
        changeset: id(n),
        lsn: u64::from(n),
        entries: entries
            .iter()
            .map(|(k, v)| ((*k).to_owned(), (*v).to_owned()))
            .collect::<BTreeMap<_, _>>(),
    }
}

#[test]
fn a_note_is_the_changeset_the_position_and_one_line_per_entry() {
    let note = note(7, &[("rebased-from", "abc"), ("git.commit", "def")]);
    assert_eq!(
        note.format(),
        format!(
            "changeset {}\nlsn 7\ngit.commit: def\nrebased-from: abc\n",
            id(7)
        )
    );
}

#[test]
fn a_note_survives_a_round_trip_with_awkward_values() {
    let original = note(
        3,
        &[
            ("a", "two\nlines"),
            ("b", "back\\slash and \\n literal"),
            ("c", ""),
            ("d", "ends with backslash \\"),
            ("e: odd", "value: with colon"),
        ],
    );
    let parsed = Note::parse("abc", &original.format()).unwrap();
    assert_eq!(parsed.changeset, original.changeset);
    assert_eq!(parsed.lsn, 3);
    assert_eq!(parsed.entries["a"], "two\nlines");
    assert_eq!(parsed.entries["b"], "back\\slash and \\n literal");
    assert_eq!(parsed.entries["c"], "");
    assert_eq!(parsed.entries["d"], "ends with backslash \\");
    assert_eq!(parsed.entries["e: odd"], "value: with colon");
}

#[test]
fn a_dangling_backslash_reads_as_itself() {
    assert_eq!(unescape("x\\"), "x\\");
    assert_eq!(escape("a\nb\\"), "a\\nb\\\\");
    assert_eq!(escape("k: v"), "k: v");
    assert_eq!(escape_key("k: v"), "k\\c v");
    assert_eq!(unescape("a\\qb"), "aqb");
}

#[test]
fn a_note_that_is_not_in_the_form_is_a_bad_object_error() {
    let good = format!("changeset {}\nlsn 1\n", id(1));
    assert!(Note::parse("c", &good).is_ok());
    for bad in [
        String::new(),
        "hello\n".to_owned(),
        "changeset nothex\nlsn 1\n".to_owned(),
        format!("changeset {}\n", id(1)),
        format!("changeset {}\nlsn x\n", id(1)),
        format!("{good}no colon here\n"),
    ] {
        let error = Note::parse("c", &bad).unwrap_err();
        assert!(
            matches!(error, Error::BadGitObject { .. }),
            "{bad:?}: {error}"
        );
    }
}

/// A repository with three commits.
fn repo(name: &str) -> (Fixture, Vec<String>) {
    let mut repo = Fixture::new(name);
    let mut ids = Vec::new();
    for n in 0..3 {
        repo.write("a", format!("{n}").as_bytes());
        ids.push(repo.commit(&format!("c{n}")));
        repo.tick();
    }
    (repo, ids)
}

#[test]
fn reading_a_commit_with_no_note_or_no_reference_is_none() {
    let (repo, ids) = repo("notes-none");
    let reader = Reader::open(repo.dir()).unwrap();
    assert_eq!(read(&reader, &ids[0]).unwrap(), None, "no reference at all");
    let mut writer = Writer::open(repo.dir(), "n").unwrap();
    let mark = write(
        &mut writer,
        None,
        &[(Parent::Commit(ids[1].clone()), note(1, &[]))],
        100,
    )
    .unwrap();
    let tip = writer.id(mark).unwrap();
    writer.finish().unwrap();
    update_ref(repo.dir(), NOTES_REF, &tip, None).unwrap();
    assert_eq!(
        read(&reader, &ids[0]).unwrap(),
        None,
        "a reference without it"
    );
    assert_eq!(read(&reader, &ids[1]).unwrap(), Some(note(1, &[])));
}

#[test]
fn a_note_in_a_foreign_form_is_a_bad_object_error() {
    let (repo, ids) = repo("notes-foreign");
    repo.git(&[
        "notes",
        "--ref=graftwood",
        "add",
        "-m",
        "just words",
        &ids[0],
    ]);
    let reader = Reader::open(repo.dir()).unwrap();
    assert!(matches!(
        read(&reader, &ids[0]),
        Err(Error::BadGitObject { .. })
    ));
}

#[test]
fn new_notes_extend_the_existing_ones_instead_of_replacing_them() {
    let (repo, ids) = repo("notes-extend");
    let mut writer = Writer::open(repo.dir(), "first").unwrap();
    let mark = write(
        &mut writer,
        None,
        &[(Parent::Commit(ids[0].clone()), note(0, &[("k", "v")]))],
        100,
    )
    .unwrap();
    let first = writer.id(mark).unwrap();
    writer.finish().unwrap();
    update_ref(repo.dir(), NOTES_REF, &first, None).unwrap();

    let mut writer = Writer::open(repo.dir(), "second").unwrap();
    let both = [
        (Parent::Commit(ids[1].clone()), note(1, &[])),
        (Parent::Commit(ids[2].clone()), note(2, &[("x", "y")])),
    ];
    let mark = write(&mut writer, Some(&first), &both, 200).unwrap();
    let second = writer.id(mark).unwrap();
    writer.finish().unwrap();
    update_ref(repo.dir(), NOTES_REF, &second, Some(&first)).unwrap();

    let reader = Reader::open(repo.dir()).unwrap();
    assert_eq!(
        read(&reader, &ids[0]).unwrap(),
        Some(note(0, &[("k", "v")]))
    );
    assert_eq!(read(&reader, &ids[1]).unwrap(), Some(note(1, &[])));
    assert_eq!(
        read(&reader, &ids[2]).unwrap(),
        Some(note(2, &[("x", "y")]))
    );
    assert_eq!(repo.git(&["rev-parse", &format!("{second}^")]), first);
}

#[test]
fn hundreds_of_notes_keep_every_earlier_note_readable() {
    let (repo, ids) = repo("notes-many");
    // A long chain of commits to annotate, written without touching a branch.
    let mut commits = Writer::open(repo.dir(), "chain").unwrap();
    let mut marks = Vec::new();
    for n in 0..300 {
        let message = format!("c{n}");
        let new = crate::git::writer::NewCommit {
            author: "A <a@x> 1 +0000",
            committer: "A <a@x> 1 +0000",
            encoding: None,
            message: message.as_bytes(),
            parent: marks
                .last()
                .map(|mark| crate::git::writer::Parent::Mark(*mark)),
            merged: &[],
            ops: &[],
        };
        marks.push(commits.commit(&new).unwrap());
    }
    let blobs: Vec<String> = marks
        .iter()
        .map(|mark| commits.id(*mark).unwrap())
        .collect();
    commits.finish().unwrap();
    let mut writer = Writer::open(repo.dir(), "many").unwrap();
    let notes: Vec<(Parent, Note)> = blobs
        .iter()
        .enumerate()
        .map(|(n, blob)| {
            (
                Parent::Commit(blob.clone()),
                note(u8::try_from(n % 200).unwrap(), &[]),
            )
        })
        .collect();
    let mark = write(&mut writer, None, &notes, 100).unwrap();
    let first = writer.id(mark).unwrap();
    writer.finish().unwrap();
    update_ref(repo.dir(), NOTES_REF, &first, None).unwrap();

    let mut writer = Writer::open(repo.dir(), "one-more").unwrap();
    let mark = write(
        &mut writer,
        Some(&first),
        &[(Parent::Commit(ids[0].clone()), note(250, &[]))],
        200,
    )
    .unwrap();
    let second = writer.id(mark).unwrap();
    writer.finish().unwrap();
    update_ref(repo.dir(), NOTES_REF, &second, Some(&first)).unwrap();

    let listed = repo.git(&["notes", "--ref=graftwood", "list"]);
    assert_eq!(listed.lines().count(), 301);
    let reader = Reader::open(repo.dir()).unwrap();
    assert_eq!(read(&reader, &blobs[299]).unwrap(), Some(note(99, &[])));
    assert_eq!(read(&reader, &ids[0]).unwrap(), Some(note(250, &[])));
}
