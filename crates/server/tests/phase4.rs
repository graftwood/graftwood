//! The Phase 4 exit test: derived data on durable stores.
//!
//! A server keeps all four derived types up to date as changesets arrive,
//! answers graph, path, blame, copy and search queries from them, and gives
//! the same answers after a restart on the same files, with the derived data
//! still present and verifying clean. Damaged derived data is repaired by
//! recomputing, never trusted.

use graftwood_core::{Change, ChangesetId, FileMode, RepoId, RepoPath};
use graftwood_server::blame::{Blame, FileBlame};
use graftwood_server::copies::{Copies, CopyKind};
use graftwood_server::derive::{DerivedType, KINDS, Maintenance};
use graftwood_server::path_history::PathIndex;
use graftwood_server::search::PathPattern;
use graftwood_server::skiplist::Skips;
use graftwood_server::{HistoryMode, NewChangeset, Server};
use graftwood_store::{DerivedStore, FsBlobStore, SqliteStore};

type Durable = Server<FsBlobStore, SqliteStore>;

fn repo() -> RepoId {
    RepoId::new("phase4").unwrap()
}

fn path(p: &str) -> RepoPath {
    RepoPath::new(p).unwrap()
}

fn open(dir: &std::path::Path) -> Durable {
    Server::new(
        FsBlobStore::open(dir.join("blobs")).unwrap(),
        SqliteStore::open(dir.join("meta.db")).unwrap(),
    )
    .with_eager::<Skips>()
    .with_eager::<PathIndex>()
    .with_eager::<Blame>()
    .with_eager::<Copies>()
}

fn commit(
    server: &Durable,
    parents: &[ChangesetId],
    files: &[(&str, &str)],
    deletes: &[&str],
    message: &str,
) -> ChangesetId {
    let mut changes = Vec::new();
    for (p, content) in files {
        let blob = server
            .upload_blob(&repo(), content.as_bytes().to_vec())
            .unwrap();
        changes.push(Change::Upsert {
            path: path(p),
            blob,
            mode: FileMode::Regular,
        });
    }
    changes.extend(deletes.iter().map(|p| Change::Delete { path: path(p) }));
    server
        .create_changeset(
            &repo(),
            NewChangeset {
                parents: parents.to_vec(),
                changes,
                author: "phase4".into(),
                message: message.into(),
                timestamp_secs: 1_700_000_000,
            },
        )
        .unwrap()
        .id
}

struct History {
    /// The first-parent line, oldest first.
    line: Vec<ChangesetId>,
    side: ChangesetId,
    rename: ChangesetId,
    copy: ChangesetId,
    tip: ChangesetId,
}

fn build(server: &Durable) -> History {
    let body: String = (0..12).map(|i| format!("fn item_{i}() {{}}\n")).collect();
    let mut line = vec![commit(
        server,
        &[],
        &[
            ("src/lib.rs", &body),
            ("src/old_name.rs", &format!("{body}// old\n")),
            ("README.md", "readme\n"),
        ],
        &[],
        "start",
    )];
    // Forty edits to one file, while other files are left alone.
    let mut text = body.clone();
    for i in 0..40 {
        text = format!("{text}// edit {i}\n");
        line.push(commit(
            server,
            &[*line.last().unwrap()],
            &[("src/lib.rs", &text)],
            &[],
            &format!("edit {i}"),
        ));
    }
    // A branch from early on, merged into the line.
    let side = commit(
        server,
        &[line[3]],
        &[("docs/side.md", "side work\n")],
        &[],
        "side",
    );
    let merged = commit(
        server,
        &[*line.last().unwrap(), side],
        &[("docs/side.md", "side work\n")],
        &[],
        "merge side",
    );
    line.push(merged);
    // A rename and a copy.
    let rename = commit(
        server,
        &[merged],
        &[("src/new_name.rs", &format!("{body}// old\n"))],
        &["src/old_name.rs"],
        "rename",
    );
    line.push(rename);
    let copy = commit(server, &[rename], &[("src/copy.rs", &text)], &[], "copy");
    line.push(copy);
    let tip = commit(
        server,
        &[copy],
        &[("README.md", "readme\nmore\n")],
        &[],
        "tail",
    );
    line.push(tip);
    History {
        line,
        side,
        rename,
        copy,
        tip,
    }
}

/// Everything the queries say, gathered so two servers can be compared.
fn answers(server: &Durable, h: &History) -> String {
    let r = repo();
    let mut out = Vec::new();
    out.push(format!(
        "anc {:?}",
        server.is_ancestor(&r, &h.side, &h.tip).unwrap()
    ));
    out.push(format!(
        "anc {:?}",
        server.is_ancestor(&r, &h.tip, &h.side).unwrap()
    ));
    out.push(format!(
        "bases {:?}",
        server.merge_bases(&r, &h.side, &h.tip).unwrap()
    ));
    let mut cursor = None;
    let mut hist = Vec::new();
    loop {
        let page = server
            .path_history(&r, &h.tip, &path("src/lib.rs"), cursor, 15)
            .unwrap();
        hist.extend(page.entries.iter().map(|e| e.id));
        match page.next {
            Some(n) => cursor = Some(n),
            None => break,
        }
    }
    out.push(format!("history {hist:?}"));
    out.push(format!(
        "blame {:?}",
        server.blame(&r, &h.tip, &path("src/lib.rs")).unwrap()
    ));
    out.push(format!(
        "copies {:?}",
        server.copies_in(&r, &h.rename).unwrap()
    ));
    out.push(format!(
        "copies {:?}",
        server.copies_in(&r, &h.copy).unwrap()
    ));
    let found = server
        .search_paths(
            &r,
            &h.tip,
            &PathPattern::new("src/*.rs", false).unwrap(),
            None,
            50,
        )
        .unwrap();
    out.push(format!(
        "search {:?}",
        found
            .files
            .iter()
            .map(|(p, _)| p.to_string())
            .collect::<Vec<_>>()
    ));
    out.join("\n")
}

#[test]
fn derived_data_answers_queries_and_survives_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let server = open(dir.path());
    let h = build(&server);
    let r = repo();

    // The answers are the right ones.
    assert!(server.is_ancestor(&r, &h.side, &h.tip).unwrap());
    assert!(!server.is_ancestor(&r, &h.tip, &h.side).unwrap());
    assert_eq!(
        server.merge_bases(&r, &h.side, &h.tip).unwrap(),
        [h.side],
        "the side branch was merged"
    );
    let hist = server
        .path_history(&r, &h.tip, &path("src/lib.rs"), None, 100)
        .unwrap();
    assert_eq!(hist.entries.len(), 41, "the start and forty edits");
    assert_eq!(
        server
            .path_history(&r, &h.tip, &path("README.md"), None, 100)
            .unwrap()
            .entries
            .len(),
        2
    );

    let Some(FileBlame::Lines(runs)) = server.blame(&r, &h.tip, &path("src/lib.rs")).unwrap()
    else {
        panic!("expected line blame")
    };
    assert_eq!(
        runs.first().unwrap().origin,
        h.line[0],
        "the original twelve lines"
    );
    assert_eq!(runs.first().unwrap().len, 12);
    assert_eq!(runs.len(), 41, "then one run for each edit");

    let renamed = server.copies_in(&r, &h.rename).unwrap();
    assert_eq!(
        (renamed.len(), renamed[0].kind, renamed[0].source.as_str()),
        (1, CopyKind::Rename, "src/old_name.rs")
    );
    let copied = server.copies_in(&r, &h.copy).unwrap();
    assert_eq!(
        (copied.len(), copied[0].kind, copied[0].source.as_str()),
        (1, CopyKind::Copy, "src/lib.rs")
    );

    let found = server
        .search_paths(
            &r,
            &h.tip,
            &PathPattern::new("src/*.rs", false).unwrap(),
            None,
            50,
        )
        .unwrap();
    assert_eq!(found.files.len(), 3, "lib, new_name and copy");

    // Every type was derived as changesets arrived, so nothing is missing.
    for kind in KINDS {
        let step = server
            .maintain(kind, Maintenance::Verify, &r, 0, 1000)
            .unwrap()
            .unwrap();
        assert_eq!((step.missing, step.mismatched), (0, 0), "{kind}");
        assert!(step.progress.complete);
    }

    let before = answers(&server, &h);
    drop(server);

    // A fresh server on the same files: nothing is held in memory.
    let restarted = open(dir.path());
    assert_eq!(answers(&restarted, &h), before);
    for kind in KINDS {
        let step = restarted
            .maintain(kind, Maintenance::Verify, &r, 0, 1000)
            .unwrap()
            .unwrap();
        assert_eq!(
            (step.missing, step.mismatched),
            (0, 0),
            "{kind} after restart"
        );
    }

    // Derived data is never trusted blindly. Damage some, and the answers are
    // unchanged because the damage is detected and recomputed.
    for id in h.line.iter().step_by(7) {
        DerivedStore::put(
            restarted.meta(),
            &r,
            Blame::KIND,
            Blame::VERSION,
            id,
            b"garbage",
        )
        .unwrap();
        DerivedStore::put(
            restarted.meta(),
            &r,
            Skips::KIND,
            Skips::VERSION,
            id,
            b"\xff",
        )
        .unwrap();
    }
    assert_eq!(answers(&restarted, &h), before);

    // Wrong but well-formed values are found by verify and fixed by recompute.
    DerivedStore::put(
        restarted.meta(),
        &r,
        Copies::KIND,
        Copies::VERSION,
        &h.rename,
        &Copies::encode(&vec![]),
    )
    .unwrap();
    let step = restarted
        .maintain("copies", Maintenance::Verify, &r, 0, 1000)
        .unwrap()
        .unwrap();
    assert_eq!(step.mismatched, 1);
    restarted
        .maintain("copies", Maintenance::Recompute, &r, 0, 1000)
        .unwrap()
        .unwrap();
    let step = restarted
        .maintain("copies", Maintenance::Verify, &r, 0, 1000)
        .unwrap()
        .unwrap();
    assert_eq!((step.missing, step.mismatched), (0, 0));
    assert_eq!(answers(&restarted, &h), before);

    // History itself is unchanged by all of this.
    let full = restarted
        .full_history(&r, &h.tip, HistoryMode::FirstParent)
        .unwrap();
    assert_eq!(full.len(), h.line.len());
}
