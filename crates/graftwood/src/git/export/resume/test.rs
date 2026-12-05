//! Tests for deciding where an export continues, against a real server and
//! repositories built with the real `git`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;

use graftwood_core::{
    Change, CreateChangeset, EntryKind, FrameWriter, ObjectId, ObjectKind, RepoPath, UpdateRef,
    object_id,
};

use super::{Start, log, resume};
use crate::git::Reader;
use crate::git::export::notes::{self, NOTES_REF, Note};
use crate::git::fixture::Fixture;
use crate::git::writer::{Parent, Writer, update_ref};
use crate::test_support::{real_server, unreachable_server};
use crate::{Error, ServerClient};

const BRANCH: &str = "refs/heads/graftwood/main";

/// A chain of `count` changesets on the server, oldest first.
fn chain(client: &ServerClient, count: usize) -> Vec<ObjectId> {
    let mut ids: Vec<ObjectId> = Vec::new();
    for n in 0..count {
        let bytes = format!("content {n}").into_bytes();
        let blob = object_id(ObjectKind::Blob, &bytes);
        let mut frames = FrameWriter::new();
        frames.push(blob, &bytes);
        client.upload_blobs(&frames.finish()).unwrap();
        let change = Change::Upsert {
            path: RepoPath::new("f").unwrap(),
            kind: EntryKind::File,
            blob,
        };
        let request = CreateChangeset::new(
            ids.last().copied().into_iter().collect(),
            vec![change],
            "test",
            format!("change {n}"),
        );
        ids.push(client.create_changeset(&request).unwrap().id);
    }
    ids
}

fn point(client: &ServerClient, name: &str, target: ObjectId) {
    client
        .update_ref(name, UpdateRef::new(None, target))
        .unwrap();
}

/// A repository with `count` commits, as an earlier export would have left it:
/// the branch at the last, and a note on each naming the matching changeset
/// unless `notes` is false.
fn exported(name: &str, changesets: &[ObjectId], notes_on: bool) -> (Fixture, Vec<String>) {
    let mut repo = Fixture::new(name);
    let mut commits = Vec::new();
    for n in 0..changesets.len() {
        repo.write("a", format!("{n}").as_bytes());
        commits.push(repo.commit(&format!("c{n}")));
        repo.tick();
    }
    update_ref(repo.dir(), BRANCH, commits.last().unwrap(), None).unwrap();
    if notes_on {
        let entries: Vec<(Parent, Note)> = commits
            .iter()
            .zip(changesets)
            .enumerate()
            .map(|(lsn, (commit, changeset))| {
                let note = Note {
                    changeset: *changeset,
                    lsn: lsn as u64,
                    entries: BTreeMap::default(),
                };
                (Parent::Commit(commit.clone()), note)
            })
            .collect();
        let mut writer = Writer::open(repo.dir(), "setup").unwrap();
        let mark = notes::write(&mut writer, None, &entries, 1).unwrap();
        let tip = writer.id(mark).unwrap();
        writer.finish().unwrap();
        update_ref(repo.dir(), NOTES_REF, &tip, None).unwrap();
    }
    (repo, commits)
}

fn ids(start: &Start) -> Vec<ObjectId> {
    start.pending.iter().map(|summary| summary.id).collect()
}

#[test]
fn a_branch_that_does_not_exist_starts_at_the_root() {
    let client = ServerClient::new(real_server());
    let changesets = chain(&client, 3);
    point(&client, "main", changesets[2]);
    let repo = Fixture::new("export-resume-fresh");
    let reader = Reader::open(repo.dir()).unwrap();
    let start = resume(&client, &reader, "main", BRANCH).unwrap();
    assert_eq!(ids(&start), changesets, "oldest first");
    assert_eq!(start.tip, changesets[2]);
    assert_eq!(start.branch_tip, None);
    assert_eq!(start.notes_tip, None);
    assert_eq!(start.after, None);
    assert!(!start.recompute);
}

#[test]
fn a_tip_with_a_note_continues_after_its_changeset() {
    let client = ServerClient::new(real_server());
    let all = chain(&client, 4);
    point(&client, "main", all[3]);
    let (repo, commits) = exported("export-resume-continue", &all[..2], true);
    let reader = Reader::open(repo.dir()).unwrap();
    let start = resume(&client, &reader, "main", BRANCH).unwrap();
    assert_eq!(ids(&start), all[2..]);
    assert_eq!(start.after, Some(all[1]));
    assert_eq!(start.branch_tip.as_deref(), Some(commits[1].as_str()));
    assert!(start.notes_tip.is_some());
    assert!(!start.recompute);
}

#[test]
fn an_up_to_date_branch_has_nothing_pending() {
    let client = ServerClient::new(real_server());
    let all = chain(&client, 3);
    point(&client, "main", all[2]);
    let (repo, _) = exported("export-resume-current", &all, true);
    let reader = Reader::open(repo.dir()).unwrap();
    let start = resume(&client, &reader, "main", BRANCH).unwrap();
    assert_eq!(ids(&start), Vec::<ObjectId>::new());
    assert_eq!(start.after, Some(all[2]));
}

#[test]
fn a_tip_with_no_note_is_recomputed_from_the_root() {
    let client = ServerClient::new(real_server());
    let all = chain(&client, 3);
    point(&client, "main", all[2]);
    let (repo, commits) = exported("export-resume-lost-notes", &all, false);
    let reader = Reader::open(repo.dir()).unwrap();
    let start = resume(&client, &reader, "main", BRANCH).unwrap();
    assert_eq!(ids(&start), all);
    assert!(start.recompute);
    assert_eq!(start.after, None);
    assert_eq!(start.branch_tip.as_deref(), Some(commits[2].as_str()));
}

#[test]
fn a_ref_moved_backward_is_diverged() {
    let client = ServerClient::new(real_server());
    let all = chain(&client, 3);
    let (repo, commits) = exported("export-resume-backward", &all, true);
    point(&client, "main", all[0]);
    let reader = Reader::open(repo.dir()).unwrap();
    let error = resume(&client, &reader, "main", BRANCH).unwrap_err();
    assert!(
        matches!(&error, Error::ExportDiverged { branch, commit, reason }
            if branch == BRANCH && *commit == commits[2] && reason.contains("first-parent line")),
        "{error}"
    );
}

#[test]
fn a_note_naming_a_changeset_the_server_lacks_is_diverged() {
    let client = ServerClient::new(real_server());
    let all = chain(&client, 2);
    point(&client, "main", all[1]);
    let stranger = object_id(ObjectKind::Changeset, b"not on this server");
    let (repo, _) = exported("export-resume-stranger", &[stranger, stranger], true);
    let reader = Reader::open(repo.dir()).unwrap();
    assert!(matches!(
        resume(&client, &reader, "main", BRANCH),
        Err(Error::ExportDiverged { .. })
    ));
}

#[test]
fn a_ref_that_does_not_exist_is_an_error() {
    let client = ServerClient::new(real_server());
    let repo = Fixture::new("export-resume-no-ref");
    let reader = Reader::open(repo.dir()).unwrap();
    let error = resume(&client, &reader, "nowhere", BRANCH).unwrap_err();
    assert!(
        matches!(&error, Error::ExportRefMissing { ref_name } if ref_name == "nowhere"),
        "{error}"
    );
}

#[test]
fn a_server_failure_is_passed_on() {
    let client = ServerClient::new(unreachable_server());
    let repo = Fixture::new("export-resume-down");
    let reader = Reader::open(repo.dir()).unwrap();
    assert!(matches!(
        resume(&client, &reader, "main", BRANCH),
        Err(Error::Request { .. })
    ));
}

#[test]
fn a_long_history_is_read_a_page_at_a_time() {
    let client = ServerClient::new(real_server());
    let all = chain(&client, 5);
    let summaries = log(&client, all[4], None, 2).unwrap();
    let got: Vec<ObjectId> = summaries.iter().map(|summary| summary.id).collect();
    assert_eq!(got, all);
    let after_two = log(&client, all[4], Some(all[1]), 2).unwrap();
    assert_eq!(after_two.len(), 3);
}
