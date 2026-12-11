//! Tests for blame: fixed histories, errors and bounds, and seeded random histories checked
//! against owners known by construction (every line's content is unique, so each line's
//! author is the changeset that inserted it).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::HashMap;

use graftwood_proto::{Change, CreateChangeset, EntryKind, ObjectId, RepoPath};

use super::{MAX_LINES, MAX_VERSIONS};
use crate::testing::simulation::Rng;
use crate::{Error, FixedClock, Repository};

fn path(text: &str) -> RepoPath {
    RepoPath::new(text).unwrap()
}

/// A repository, and a way to add changesets to one line of history.
struct History {
    repo: Repository,
    tip: Option<ObjectId>,
}

impl History {
    fn new() -> Self {
        Self {
            repo: Repository::with_clock(FixedClock(1)),
            tip: None,
        }
    }

    /// Writes `body` to `at` in a new changeset on the tip and returns its id.
    fn write(&mut self, at: &str, body: &str) -> ObjectId {
        let blob = self.repo.put_blob(body.as_bytes()).unwrap();
        self.commit(vec![Change::Upsert {
            path: path(at),
            kind: EntryKind::File,
            blob,
        }])
    }

    fn remove(&mut self, at: &str) -> ObjectId {
        self.commit(vec![Change::Delete { path: path(at) }])
    }

    fn commit(&mut self, changes: Vec<Change>) -> ObjectId {
        let message = format!("change {}", self.repo.log_len());
        let info = self
            .repo
            .create_changeset(CreateChangeset::new(
                self.tip.into_iter().collect(),
                changes,
                "test",
                message,
            ))
            .unwrap();
        self.tip = Some(info.id);
        info.id
    }

    /// The owner of each line, from the runs.
    fn owners(&self, changeset: ObjectId, at: &str) -> Vec<ObjectId> {
        let answer = self.repo.blame(changeset, &path(at)).unwrap();
        let mut owners = Vec::new();
        let mut next = 1;
        for run in &answer.runs {
            assert_eq!(run.start, next, "runs are in order and leave no gap");
            owners.extend(std::iter::repeat_n(run.changeset, run.lines as usize));
            next += run.lines;
        }
        assert_eq!(u32::try_from(owners.len()).unwrap(), answer.lines);
        owners
    }
}

#[test]
fn each_line_belongs_to_the_changeset_that_wrote_it_and_runs_merge() {
    let mut h = History::new();
    let c1 = h.write("f.txt", "one\ntwo\nthree\n");
    let c2 = h.write("f.txt", "one\ntwo\nTWO AND A HALF\nthree\n");
    let c3 = h.write("f.txt", "ONE\ntwo\nTWO AND A HALF\nthree\n");
    assert_eq!(h.owners(c3, "f.txt"), [c3, c1, c2, c1]);
    let answer = h.repo.blame(c3, &path("f.txt")).unwrap();
    assert_eq!(
        answer.runs.len(),
        4,
        "no two neighbours share an owner here"
    );
    // At an older changeset the answer is that changeset's: blame is about the snapshot named.
    assert_eq!(h.owners(c2, "f.txt"), [c1, c1, c2, c1]);
    assert_eq!(h.owners(c1, "f.txt"), [c1, c1, c1]);
    // Neighbours with one owner are one run.
    let runs = h.repo.blame(c2, &path("f.txt")).unwrap().runs;
    assert_eq!(
        runs.iter()
            .map(|run| (run.start, run.lines))
            .collect::<Vec<_>>(),
        [(1, 2), (3, 1), (4, 1)]
    );
}

#[test]
fn a_line_unchanged_across_many_changesets_keeps_its_oldest_owner() {
    let mut h = History::new();
    let first = h.write("f.txt", "keep\nmiddle 0\n");
    let mut last = first;
    for n in 1..=5 {
        last = h.write("f.txt", &format!("keep\nmiddle {n}\n"));
    }
    assert_eq!(h.owners(last, "f.txt"), [first, last]);
    // A changeset that touches another file leaves this file's owners alone.
    let other = h.write("g.txt", "elsewhere\n");
    assert_eq!(h.owners(other, "f.txt"), [first, last]);
}

#[test]
fn a_file_deleted_and_added_again_is_owned_by_the_add_and_a_final_line_needs_no_newline() {
    let mut h = History::new();
    h.write("f.txt", "old one\nold two\n");
    h.remove("f.txt");
    let again = h.write("f.txt", "old one\nnew two");
    // The path did not exist between them, so even the line that matches the old file is the add's.
    assert_eq!(h.owners(again, "f.txt"), [again, again]);
    let answer = h.repo.blame(again, &path("f.txt")).unwrap();
    assert_eq!((answer.lines, answer.runs.len()), (2, 1));
}

#[test]
fn an_empty_file_has_no_runs_and_the_errors_are_the_ones_the_spec_names() {
    let mut h = History::new();
    let empty = h.write("empty.txt", "");
    let answer = h.repo.blame(empty, &path("empty.txt")).unwrap();
    assert_eq!((answer.lines, answer.runs.len()), (0, 0));

    let binary = h.write("bin", "text\0more");
    assert!(matches!(
        h.repo.blame(binary, &path("bin")),
        Err(Error::Malformed { .. })
    ));
    let nested = h.write("dir/file.txt", "x\n");
    assert!(matches!(
        h.repo.blame(nested, &path("dir")),
        Err(Error::NoSuchPath { .. })
    ));
    assert!(matches!(
        h.repo.blame(nested, &path("missing.txt")),
        Err(Error::NoSuchPath { .. })
    ));
    assert!(matches!(
        h.repo
            .blame(ObjectId::from_bytes([9; 32]), &path("empty.txt")),
        Err(Error::NotFound(_))
    ));
    // A symlink is not a file to blame.
    let target = h.repo.put_blob(b"f.txt").unwrap();
    let link = h.commit(vec![Change::Upsert {
        path: path("link"),
        kind: EntryKind::Symlink,
        blob: target,
    }]);
    assert!(matches!(
        h.repo.blame(link, &path("link")),
        Err(Error::NoSuchPath { .. })
    ));
}

#[test]
fn a_file_with_too_many_lines_and_a_path_with_too_many_versions_are_refused() {
    let mut h = History::new();
    let wide = h.write("wide.txt", &"\n".repeat(MAX_LINES + 1));
    assert!(matches!(
        h.repo.blame(wide, &path("wide.txt")),
        Err(Error::LimitExceeded { limit }) if limit == MAX_LINES as u64
    ));
    let exact = h.write("exact.txt", &"\n".repeat(MAX_LINES));
    assert_eq!(
        h.repo.blame(exact, &path("exact.txt")).unwrap().lines,
        u32::try_from(MAX_LINES).unwrap()
    );

    let mut h = History::new();
    let mut last = h.write("f.txt", "0\n");
    for n in 1..=MAX_VERSIONS {
        last = h.write("f.txt", &format!("{n}\n"));
    }
    assert!(matches!(
        h.repo.blame(last, &path("f.txt")),
        Err(Error::LimitExceeded { limit }) if limit == MAX_VERSIONS as u64
    ));
}

/// One version of the file: each line is `(text, writer)`, and every `text` is unique across the history.
type Version = Vec<(String, usize)>;

/// A random history of one file made of unique lines, as the versions and the changeset of each.
fn random_history(seed: u64) -> (History, Vec<ObjectId>, Vec<Version>) {
    let mut rng = Rng::new(seed);
    let mut h = History::new();
    let (mut ids, mut versions): (Vec<ObjectId>, Vec<Version>) = (Vec::new(), Vec::new());
    let mut current: Version = Vec::new();
    let mut exists = false;
    let mut counter = 0;
    for step in 0..=(7 + rng.below(8)) {
        let id;
        match (exists, rng.below(10)) {
            // Delete the file now and then; the next write re-creates it.
            (true, 0) => {
                id = h.remove("f.txt");
                current.clear();
                exists = false;
            }
            // A changeset that does not touch the file.
            (_, 1) => {
                id = h.write("other.txt", &format!("noise {step}\n"));
            }
            _ => {
                if exists {
                    current.retain(|_| rng.below(4) != 0);
                } else {
                    current.clear();
                }
                for _ in 0..=rng.below(4) {
                    let at = rng.below(current.len() + 1);
                    counter += 1;
                    current.insert(at, (format!("line {counter}\n"), step));
                }
                let body: String = current.iter().map(|(text, _)| text.as_str()).collect();
                id = h.write("f.txt", &body);
                exists = true;
            }
        }
        ids.push(id);
        versions.push(current.clone());
    }
    (h, ids, versions)
}

#[test]
fn random_histories_agree_with_the_owners_known_by_construction() {
    for seed in 0..60 {
        let (h, ids, versions) = random_history(seed);
        // The writer recorded for a line is a step, and the step's changeset is `ids[step]`.
        for (at, version) in versions.iter().enumerate() {
            if version.is_empty() {
                continue;
            }
            let got = h.owners(ids[at], "f.txt");
            let want: Vec<ObjectId> = version.iter().map(|(_, writer)| ids[*writer]).collect();
            assert_eq!(got, want, "seed {seed}, after step {at}");
        }
    }
}

#[test]
fn the_runs_always_cover_the_file_exactly_once() {
    let (h, ids, versions) = random_history(99);
    let mut seen: HashMap<usize, usize> = HashMap::new();
    for (at, version) in versions.iter().enumerate() {
        if version.is_empty() {
            continue;
        }
        let answer = h.repo.blame(ids[at], &path("f.txt")).unwrap();
        let total: u32 = answer.runs.iter().map(|run| run.lines).sum();
        assert_eq!(total, answer.lines);
        assert_eq!(answer.lines as usize, version.len());
        seen.insert(at, answer.runs.len());
    }
    assert!(!seen.is_empty());
}
