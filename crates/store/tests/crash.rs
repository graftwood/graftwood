//! Crash-safety and multi-process tests.
//!
//! These run the real stores in child processes, kill them with SIGKILL in the
//! middle of writing, and then reopen the data to check what survived. A store
//! passes if, after any crash:
//!
//! - everything it acknowledged (a write call that returned) is present,
//! - nothing half-written is ever visible, and
//! - every invariant of the data still holds (contiguous sequence numbers,
//!   linear ref history, correct generation numbers, hashes that match).
//!
//! The same binary is both parent and child: the `child_*` tests do nothing
//! unless `GRAFTWOOD_CRASH_DIR` is set, and the parent re-runs itself with just
//! one of them selected. Children print `ACK ...` lines only after a write has
//! returned, so the parent knows exactly what was promised to be durable.

use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::Duration;

use graftwood_core::integrity::open_blob_frame;
use graftwood_core::{
    Blob, BlobId, Change, Changeset, ChangesetId, FileMode, RefName, RepoId, RepoPath,
};
use graftwood_store::{
    AncestryIndex, BlobStore, CasOutcome, ChangesetLog, FsBlobStore, RefStore, SqliteStore,
};

const DIR_VAR: &str = "GRAFTWOOD_CRASH_DIR";
const ID_VAR: &str = "GRAFTWOOD_CRASH_ID";
const WATCHDOG: Duration = Duration::from_secs(120);

fn repo() -> RepoId {
    RepoId::new("crash").unwrap()
}

fn main_ref() -> RefName {
    RefName::new("main").unwrap()
}

/// `get` exists on both the changeset log and the ref store, so name which.
fn main_target(store: &SqliteStore) -> Option<ChangesetId> {
    RefStore::get(store, &repo(), &main_ref()).unwrap()
}

fn changeset_of(store: &SqliteStore, id: &ChangesetId) -> Option<Changeset> {
    ChangesetLog::get(store, &repo(), id).unwrap()
}

// ---------------------------------------------------------------------------
// Child side

/// The content of blob number `i`: a mix of tiny, compressible and noisy.
fn blob_for(i: u64) -> Blob {
    let content = if i.is_multiple_of(5) {
        format!("compressible blob {i}. ")
            .repeat(15_000)
            .into_bytes()
    } else if i.is_multiple_of(7) {
        let mut state = 0x9e37_79b9_7f4a_7c15u64 ^ i;
        (0..100_000)
            .map(|_| {
                state ^= state << 13;
                state ^= state >> 7;
                state ^= state << 17;
                (state >> 32) as u8
            })
            .collect()
    } else {
        format!("small blob {i}").into_bytes()
    };
    Blob::new(content).unwrap()
}

fn child_dir() -> Option<PathBuf> {
    env::var(DIR_VAR).ok().map(PathBuf::from)
}

fn child_id() -> u64 {
    env::var(ID_VAR)
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

/// Writes blobs forever, acknowledging each after `put` returns.
#[test]
fn child_fs_writer() {
    let Some(dir) = child_dir() else { return };
    let store = FsBlobStore::open(dir).unwrap();
    let start = child_id();
    let mut i = start;
    loop {
        store.put(&repo(), &blob_for(i)).unwrap();
        println!("ACK {i}");
        i += 1;
    }
}

/// Writes a fixed set of blobs, in an order that depends on the child's ID, so
/// that several children write the same blobs at the same time.
#[test]
fn child_fs_contender() {
    let Some(dir) = child_dir() else { return };
    let store = FsBlobStore::open(dir).unwrap();
    let id = child_id();
    for n in 0..60u64 {
        let i = (n * 7 + id * 13) % 60;
        store.put(&repo(), &blob_for(i)).unwrap();
        // And one of its own.
        store
            .put(
                &repo(),
                &Blob::new(format!("own {id} {n}").into_bytes()).unwrap(),
            )
            .unwrap();
    }
    println!("DONE");
}

fn changeset(parent: Option<ChangesetId>, tag: &str) -> Changeset {
    Changeset::new(
        parent.into_iter().collect(),
        vec![Change::Upsert {
            path: RepoPath::new("f").unwrap(),
            blob: BlobId::of(tag.as_bytes()),
            mode: FileMode::Regular,
        }],
        "crash".into(),
        tag.into(),
        1,
    )
    .unwrap()
}

/// Extends the changeset chain and moves `main` along it, acknowledging each
/// step after both writes returned.
#[test]
fn child_sqlite_writer() {
    let Some(dir) = child_dir() else { return };
    let store = SqliteStore::open(dir.join("graftwood.db")).unwrap();
    let mut head: Option<ChangesetId> = store
        .scan(&repo(), 0, usize::MAX / 2)
        .unwrap()
        .last()
        .map(|e| e.id);
    for _ in 0.. {
        let seq_hint = store.scan(&repo(), 0, usize::MAX / 2).unwrap().len() + 1;
        let cs = changeset(head, &format!("link {seq_hint}"));
        let appended = store.append(&repo(), &cs).unwrap();
        let current = main_target(&store);
        let cas = store
            .compare_and_swap(&repo(), &main_ref(), current, Some(cs.id()))
            .unwrap();
        let CasOutcome::Updated { seq: ref_seq } = cas else {
            panic!("a lone writer lost a compare-and-swap: {cas:?}");
        };
        head = Some(cs.id());
        println!("ACK {} {}", appended.entry.seq, ref_seq);
    }
}

/// Several of these run at once against one database file. Each adds changesets
/// under a shared root and moves `main` with a retry loop.
#[test]
fn child_sqlite_contender() {
    let Some(dir) = child_dir() else { return };
    let store = SqliteStore::open(dir.join("graftwood.db")).unwrap();
    let id = child_id();
    let root = store.scan(&repo(), 0, 1).unwrap()[0].id;
    for n in 0..40u64 {
        let cs = changeset(Some(root), &format!("contender {id} {n}"));
        store.append(&repo(), &cs).unwrap();
        loop {
            let current = main_target(&store);
            let outcome = store
                .compare_and_swap(&repo(), &main_ref(), current, Some(cs.id()))
                .unwrap();
            if matches!(outcome, CasOutcome::Updated { .. }) {
                break;
            }
        }
    }
    println!("DONE");
}

// ---------------------------------------------------------------------------
// Parent side

fn spawn_child(test: &str, dir: &Path, id: u64) -> Child {
    Command::new(env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture", "--test-threads=1"])
        .env(DIR_VAR, dir)
        .env(ID_VAR, id.to_string())
        .stdout(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()
        .unwrap()
}

/// The text after `tag` in `line`. The test harness prints `test <name> ... `
/// before a test's first line of output, so the tag is not always at the start.
fn marker<'a>(line: &'a str, tag: &str) -> Option<&'a str> {
    line.find(tag).map(|at| &line[at + tag.len()..])
}

/// Lines the child printed, delivered as they arrive. A final line cut short
/// by the kill has no newline and is dropped.
fn lines(child: &mut Child) -> Receiver<String> {
    let (tx, rx) = mpsc::channel();
    let stdout = child.stdout.take().unwrap();
    thread::spawn(move || {
        let mut reader = BufReader::new(stdout);
        loop {
            let mut line = String::new();
            match reader.read_line(&mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) if line.ends_with('\n') => {
                    let _ = tx.send(line.trim_end().to_owned());
                }
                Ok(_) => return,
            }
        }
    });
    rx
}

/// Let `child` run until it has acknowledged `acks` writes, kill it hard, and
/// return every acknowledgement it printed (including ones in flight).
fn kill_after(child: &mut Child, acks: usize) -> Vec<String> {
    let rx = lines(child);
    let mut seen = Vec::new();
    while seen.len() < acks {
        match rx.recv_timeout(WATCHDOG) {
            Ok(line) => {
                if let Some(rest) = marker(&line, "ACK ") {
                    seen.push(rest.to_owned());
                }
            }
            Err(_) => {
                let _ = child.kill();
                panic!(
                    "child produced {} of {acks} acknowledgements in time",
                    seen.len()
                );
            }
        }
    }
    child.kill().unwrap(); // SIGKILL: no cleanup, no destructors, no flushing
    child.wait().unwrap();
    // The pipe may still hold acknowledgements printed before the kill.
    while let Ok(line) = rx.recv_timeout(Duration::from_millis(200)) {
        if let Some(rest) = marker(&line, "ACK ") {
            seen.push(rest.to_owned());
        }
    }
    seen
}

fn wait_for_done(mut child: Child) {
    let rx = lines(&mut child);
    let mut done = false;
    while let Ok(line) = rx.recv_timeout(WATCHDOG) {
        if marker(&line, "DONE").is_some() {
            done = true;
            break;
        }
    }
    let status = child.wait().unwrap();
    assert!(done && status.success(), "child failed: {status}");
}

/// Check every stored blob under `root` against the ID in its path.
fn verify_all_blobs(store: &FsBlobStore) -> BTreeSet<BlobId> {
    let mut found = BTreeSet::new();
    let blobs = store.root().join(repo().as_str()).join("blobs");
    for fan in fs::read_dir(&blobs).unwrap() {
        let fan = fan.unwrap();
        for file in fs::read_dir(fan.path()).unwrap() {
            let file = file.unwrap();
            let hex = format!(
                "{}{}",
                fan.file_name().to_string_lossy(),
                file.file_name().to_string_lossy()
            );
            let id = BlobId::from_hex(&hex).expect("file name is a blob ID");
            let frame = fs::read(file.path()).unwrap();
            open_blob_frame(&id, &frame)
                .unwrap_or_else(|err| panic!("stored blob {hex} is damaged: {err}"));
            found.insert(id);
        }
    }
    found
}

#[test]
fn fs_blob_store_survives_repeated_kills() {
    let dir = tempfile::tempdir().unwrap();
    let mut next = 0u64;
    let mut acknowledged = BTreeSet::new();

    for round in 0..6u64 {
        let mut child = spawn_child("child_fs_writer", dir.path(), next);
        let acks = kill_after(&mut child, 8 + (round as usize * 11) % 40);
        for ack in &acks {
            acknowledged.insert(ack.parse::<u64>().unwrap());
        }
        next = acknowledged.iter().max().unwrap() + 1;

        // Reopen as a fresh process would, and sweep up abandoned temp files.
        let store = FsBlobStore::open(dir.path()).unwrap();
        store.remove_stale_temp_files(Duration::ZERO).unwrap();

        let present = verify_all_blobs(&store);
        for i in &acknowledged {
            let id = blob_for(*i).id();
            assert!(
                present.contains(&id),
                "round {round}: acknowledged blob {i} was lost"
            );
            let got = store.get(&repo(), &id).unwrap().unwrap();
            assert_eq!(got.content(), blob_for(*i).content());
        }
        // No leftovers once the sweep has run.
        let tmp = dir.path().join(repo().as_str()).join("tmp");
        assert_eq!(fs::read_dir(tmp).map(|d| d.count()).unwrap_or(0), 0);
    }
    assert!(acknowledged.len() >= 100, "{}", acknowledged.len());
}

#[test]
fn fs_blob_store_with_concurrent_processes() {
    let dir = tempfile::tempdir().unwrap();
    let children: Vec<Child> = (0..4)
        .map(|id| spawn_child("child_fs_contender", dir.path(), id))
        .collect();
    for child in children {
        wait_for_done(child);
    }

    let store = FsBlobStore::open(dir.path()).unwrap();
    verify_all_blobs(&store);
    for i in 0..60 {
        let b = blob_for(i);
        assert_eq!(
            store.get(&repo(), &b.id()).unwrap().unwrap().content(),
            b.content()
        );
    }
    for id in 0..4u64 {
        for n in 0..60u64 {
            let own = Blob::new(format!("own {id} {n}").into_bytes()).unwrap();
            assert!(store.contains(&repo(), &own.id()).unwrap());
        }
    }
}

/// Everything that must hold of the changeset chain and ref history, however
/// the writer ended. Returns (changesets, ref updates).
fn verify_sqlite(path: &Path) -> (usize, usize) {
    let store = SqliteStore::open(path).unwrap();

    // The database file itself is structurally sound.
    let raw = rusqlite::Connection::open(path).unwrap();
    let check: String = raw
        .query_row("PRAGMA integrity_check", [], |row| row.get(0))
        .unwrap();
    assert_eq!(check, "ok");

    // The log: contiguous sequence numbers, intact changesets, and a chain
    // whose generation numbers count up.
    let log = store.scan(&repo(), 0, usize::MAX / 2).unwrap();
    for (i, entry) in log.iter().enumerate() {
        assert_eq!(entry.seq, i as u64 + 1, "sequence numbers have a gap");
        let cs = changeset_of(&store, &entry.id).expect("logged changeset is readable");
        assert_eq!(cs.id(), entry.id);
        let expected_parent = i.checked_sub(1).map(|p| log[p].id);
        assert_eq!(cs.parents().first().copied(), expected_parent);
        assert_eq!(
            store.generation(&repo(), &entry.id).unwrap(),
            Some(i as u64 + 1)
        );
        assert_eq!(
            store.parents(&repo(), &entry.id).unwrap().unwrap(),
            cs.parents().to_vec()
        );
    }

    // The ref history is one unbroken chain, and everything it points at exists.
    let updates = store.ref_updates(&repo(), 0, usize::MAX / 2).unwrap();
    for (i, update) in updates.iter().enumerate() {
        assert_eq!(update.seq, i as u64 + 1);
        let expected_old = i.checked_sub(1).and_then(|p| updates[p].new);
        assert_eq!(update.old, expected_old, "ref history is not linear");
        assert!(store.contains(&repo(), &update.new.unwrap()).unwrap());
    }
    assert_eq!(main_target(&store), updates.last().and_then(|u| u.new));
    (log.len(), updates.len())
}

#[test]
fn sqlite_store_survives_repeated_kills() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graftwood.db");
    let mut last_acked = (0u64, 0u64);

    for round in 0..6u64 {
        let mut child = spawn_child("child_sqlite_writer", dir.path(), 0);
        let acks = kill_after(&mut child, 5 + (round as usize * 7) % 25);
        for ack in &acks {
            let mut parts = ack.split(' ');
            let seq: u64 = parts.next().unwrap().parse().unwrap();
            let ref_seq: u64 = parts.next().unwrap().parse().unwrap();
            last_acked = (last_acked.0.max(seq), last_acked.1.max(ref_seq));
        }

        let (changesets, ref_updates) = verify_sqlite(&path);
        // Nothing acknowledged was lost. Work in flight at the kill may or may
        // not have landed, and either is fine.
        assert!(
            changesets as u64 >= last_acked.0,
            "round {round}: lost changesets"
        );
        assert!(
            ref_updates as u64 >= last_acked.1,
            "round {round}: lost ref updates"
        );
        assert!(changesets >= ref_updates);
    }
    assert!(last_acked.0 >= 30, "{last_acked:?}");
}

#[test]
fn sqlite_store_with_concurrent_processes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("graftwood.db");
    {
        let store = SqliteStore::open(&path).unwrap();
        let root = changeset(None, "root");
        store.append(&repo(), &root).unwrap();
        store
            .compare_and_swap(&repo(), &main_ref(), None, Some(root.id()))
            .unwrap();
    }

    let children: Vec<Child> = (0..4)
        .map(|id| spawn_child("child_sqlite_contender", dir.path(), id))
        .collect();
    for child in children {
        wait_for_done(child);
    }

    // The contenders' changesets all hang off the root, so the chain checks in
    // `verify_sqlite` do not apply. Check the invariants that do.
    let store = SqliteStore::open(&path).unwrap();
    let log = store.scan(&repo(), 0, 10_000).unwrap();
    assert_eq!(log.len(), 1 + 4 * 40);
    assert_eq!(
        log.iter().map(|e| e.seq).collect::<Vec<_>>(),
        (1..=log.len() as u64).collect::<Vec<_>>()
    );
    let distinct: BTreeSet<_> = log.iter().map(|e| e.id).collect();
    assert_eq!(distinct.len(), log.len());
    for entry in &log {
        assert!(changeset_of(&store, &entry.id).is_some());
        let generation = if entry.seq == 1 { 1 } else { 2 };
        assert_eq!(
            store.generation(&repo(), &entry.id).unwrap(),
            Some(generation)
        );
    }

    let updates = store.ref_updates(&repo(), 0, 10_000).unwrap();
    assert_eq!(
        updates.len(),
        1 + 4 * 40,
        "every move happened exactly once"
    );
    for pair in updates.windows(2) {
        assert_eq!(pair[1].seq, pair[0].seq + 1);
        assert_eq!(pair[1].old, pair[0].new, "ref history is not linear");
    }
    assert_eq!(main_target(&store), updates.last().unwrap().new);
}

/// A blob must appear all at once. Readers polling while a writer stores large
/// blobs may see nothing or the whole blob, never a prefix of it. This is what
/// writing to a temporary file and renaming guarantees. Killing a process
/// cannot test it, since the kernel finishes a `write` that has started.
#[test]
fn fs_readers_never_see_a_partial_blob() {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    let dir = tempfile::tempdir().unwrap();
    let store = Arc::new(FsBlobStore::open(dir.path()).unwrap());

    // Large, incompressible blobs keep each write long enough to be observed.
    let blobs: Vec<Blob> = (0..24u64)
        .map(|i| {
            let mut state = 0x1234_5678_9abc_def0u64 ^ (i + 1);
            let content: Vec<u8> = (0..4_000_000)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    (state >> 32) as u8
                })
                .collect();
            Blob::new(content).unwrap()
        })
        .collect();
    let ids: Vec<BlobId> = blobs.iter().map(Blob::id).collect();
    let done = Arc::new(AtomicBool::new(false));

    let readers: Vec<_> = (0..4)
        .map(|_| {
            let (store, ids, done) = (Arc::clone(&store), ids.clone(), Arc::clone(&done));
            thread::spawn(move || {
                let mut seen_whole = 0u64;
                while !done.load(Ordering::Relaxed) {
                    for id in &ids {
                        // `get` verifies the content against the ID, so a
                        // prefix of a blob is an error, not a short blob.
                        if store.get(&repo(), id).unwrap().is_some() {
                            seen_whole += 1;
                        }
                    }
                }
                seen_whole
            })
        })
        .collect();

    for blob in &blobs {
        store.put(&repo(), blob).unwrap();
    }
    done.store(true, Ordering::Relaxed);
    let seen: u64 = readers.into_iter().map(|r| r.join().unwrap()).sum();
    // The readers did observe finished blobs, so the test was not vacuous.
    assert!(seen > 0);
    for blob in &blobs {
        assert_eq!(
            store.get(&repo(), &blob.id()).unwrap().unwrap().content(),
            blob.content()
        );
    }
}
