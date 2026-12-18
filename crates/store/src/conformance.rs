//! A conformance suite that every store implementation must pass.
//!
//! Each function takes a factory that makes a fresh, empty store and runs a
//! series of checks against the trait contract, panicking on the first
//! violation. Backends call these from their own tests:
//!
//! ```ignore
//! #[test]
//! fn conforms() {
//!     graftwood_store::conformance::blob_store(MyStore::new_temp);
//! }
//! ```
//!
//! The suite covers behaviour any implementation must share (idempotent
//! writes, repository isolation, ordering, compare-and-swap, and concurrent
//! writers). Backend-specific concerns, such as surviving a restart or a
//! crash, are tested by the backends themselves.

use std::sync::Arc;
use std::thread;

use graftwood_core::frame;
use graftwood_core::{
    Blob, BlobId, Change, Changeset, ChangesetId, FileMode, Name, RefName, RepoId, RepoPath, Tree,
    TreeEntry,
};

use crate::{
    AncestryIndex, BlobStore, CasOutcome, ChangesetLog, DerivedStore, GitCommitMap, GitOid,
    LogEntry, RefStore, StoreError, TreeStore,
};

const THREADS: usize = 8;

fn repo(name: &str) -> RepoId {
    RepoId::new(name).unwrap()
}

fn noise(len: usize) -> Vec<u8> {
    let mut state = 0x2545_f491_4f6c_dd1du64;
    (0..len)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 32) as u8
        })
        .collect()
}

fn compressible(len: usize) -> Vec<u8> {
    b"graftwood stores blobs compressed. "
        .iter()
        .copied()
        .cycle()
        .take(len)
        .collect()
}

fn blob(content: Vec<u8>) -> Blob {
    Blob::new(content).unwrap()
}

/// A distinct changeset for each `tag`, with the given parents.
fn changeset(parents: &[ChangesetId], tag: &str) -> Changeset {
    Changeset::new(
        parents.to_vec(),
        vec![Change::Upsert {
            path: RepoPath::new("file.txt").unwrap(),
            blob: BlobId::of(tag.as_bytes()),
            mode: FileMode::Regular,
        }],
        "tester".to_owned(),
        tag.to_owned(),
        1_700_000_000,
    )
    .unwrap()
}

fn cid(n: u8) -> ChangesetId {
    ChangesetId::from_bytes([n; 32])
}

fn ref_name(name: &str) -> RefName {
    RefName::new(name).unwrap()
}

// ---------------------------------------------------------------------------
// Blob stores

/// Run every blob store check against fresh stores from `make`.
pub fn blob_store<S: BlobStore + 'static>(make: impl Fn() -> S) {
    blobs_round_trip(&make());
    missing_blobs(&make());
    blob_writes_are_idempotent(&make());
    blobs_are_isolated_by_repo(&make());
    verified_frames_reject_wrong_content(&make());
    many_blobs(&make());
    blob_batches(&make);
    concurrent_blob_writes(Arc::new(make()));
}

fn blobs_round_trip<S: BlobStore>(store: &S) {
    let r = repo("blobs");
    let all_bytes: Vec<u8> = (0..=255).cycle().take(1000).collect();
    for content in [
        Vec::new(),
        b"hi".to_vec(),
        all_bytes,
        compressible(200_000),
        noise(60_000),
        b"line\r\nendings\n".to_vec(),
    ] {
        let b = blob(content.clone());
        let id = store.put(&r, &b).unwrap();
        assert_eq!(id, b.id());
        assert!(store.contains(&r, &id).unwrap());

        let got = store.get(&r, &id).unwrap().expect("blob present");
        assert_eq!(got.content(), content, "len {}", content.len());

        // The stored frame opens to the same content.
        let framed = store.get_frame(&r, &id).unwrap().expect("frame present");
        assert_eq!(frame::decode(&framed).unwrap(), content);
    }
}

fn missing_blobs<S: BlobStore>(store: &S) {
    let r = repo("blobs");
    let id = BlobId::of(b"never stored");
    assert!(!store.contains(&r, &id).unwrap());
    assert!(store.get(&r, &id).unwrap().is_none());
    assert!(store.get_frame(&r, &id).unwrap().is_none());
}

fn blob_writes_are_idempotent<S: BlobStore>(store: &S) {
    let r = repo("blobs");
    let b = blob(compressible(5000));
    let first = store.put(&r, &b).unwrap();
    let second = store.put(&r, &b).unwrap();
    assert_eq!(first, second);
    assert_eq!(
        store.get(&r, &first).unwrap().unwrap().content(),
        b.content()
    );

    // Raw frame writes are idempotent too, whether or not the first one won.
    let framed = frame::encode(b.content()).unwrap();
    store.put_frame(&r, &first, &framed).unwrap();
    store.put_frame(&r, &first, &framed).unwrap();
    assert_eq!(
        store.get(&r, &first).unwrap().unwrap().content(),
        b.content()
    );
}

fn blobs_are_isolated_by_repo<S: BlobStore>(store: &S) {
    let (a, b) = (repo("repo-a"), repo("repo-b"));
    let content = blob(b"only in a".to_vec());
    let id = store.put(&a, &content).unwrap();
    assert!(store.contains(&a, &id).unwrap());
    assert!(!store.contains(&b, &id).unwrap());
    assert!(store.get(&b, &id).unwrap().is_none());
    assert!(store.get_frame(&b, &id).unwrap().is_none());

    // The same content in both repositories is two independent copies.
    store.put(&b, &content).unwrap();
    assert!(store.contains(&b, &id).unwrap());
}

fn verified_frames_reject_wrong_content<S: BlobStore>(store: &S) {
    let r = repo("blobs");
    let good = frame::encode(b"abc").unwrap();
    store
        .put_frame_verified(&r, &BlobId::of(b"abc"), &good)
        .unwrap();
    assert_eq!(
        store
            .get(&r, &BlobId::of(b"abc"))
            .unwrap()
            .unwrap()
            .content(),
        b"abc"
    );

    // A valid frame for different content under this ID.
    let other = BlobId::of(b"something else");
    let err = store.put_frame_verified(&r, &other, &good).unwrap_err();
    assert!(matches!(err, StoreError::Integrity(_)), "{err}");
    assert!(!store.contains(&r, &other).unwrap(), "nothing was stored");

    // Garbage and empty frames.
    for bad in [&[9u8, 9, 9][..], &[]] {
        let id = BlobId::of(bad);
        assert!(store.put_frame_verified(&r, &id, bad).is_err());
        assert!(!store.contains(&r, &id).unwrap());
    }
}

fn many_blobs<S: BlobStore>(store: &S) {
    let r = repo("blobs");
    let mut ids = Vec::new();
    for i in 0..100u32 {
        let content = format!("blob number {i}\n").repeat(1 + (i as usize % 7));
        ids.push((
            store.put(&r, &blob(content.clone().into_bytes())).unwrap(),
            content,
        ));
    }
    for (id, content) in ids {
        assert_eq!(
            store.get(&r, &id).unwrap().unwrap().content(),
            content.as_bytes()
        );
    }
}

fn concurrent_blob_writes<S: BlobStore + 'static>(store: Arc<S>) {
    let r = repo("blobs");
    let shared = blob(compressible(100_000));
    let handles: Vec<_> = (0..THREADS)
        .map(|t| {
            let store = Arc::clone(&store);
            let r = r.clone();
            let shared = shared.clone();
            thread::spawn(move || {
                // Everyone writes the same blob, plus one of their own.
                let own = blob(format!("thread {t}").into_bytes());
                for _ in 0..5 {
                    store.put(&r, &shared).unwrap();
                }
                store.put(&r, &own).unwrap();
                own.id()
            })
        })
        .collect();
    let own_ids: Vec<BlobId> = handles.into_iter().map(|h| h.join().unwrap()).collect();

    assert_eq!(
        store.get(&r, &shared.id()).unwrap().unwrap().content(),
        shared.content()
    );
    for (t, id) in own_ids.iter().enumerate() {
        let got = store.get(&r, id).unwrap().unwrap();
        assert_eq!(got.content(), format!("thread {t}").as_bytes());
    }
}

// ---------------------------------------------------------------------------
// Changeset logs

/// Run every changeset-log check against fresh stores from `make`.
pub fn changeset_log<S: ChangesetLog + 'static>(make: impl Fn() -> S) {
    append_and_get(&make());
    appends_are_idempotent(&make());
    sequence_numbers_and_scan(&make());
    missing_parents_are_rejected(&make());
    merge_changesets(&make());
    logs_are_isolated_by_repo(&make());
    missing_changesets(&make());
    concurrent_distinct_appends(Arc::new(make()));
    concurrent_identical_appends(Arc::new(make()));
}

fn append_chain<S: ChangesetLog>(store: &S, r: &RepoId, len: usize) -> Vec<ChangesetId> {
    let mut ids: Vec<ChangesetId> = Vec::new();
    for i in 0..len {
        let parents: Vec<ChangesetId> = ids.last().copied().into_iter().collect();
        let cs = changeset(&parents, &format!("chain {i}"));
        ids.push(store.append(r, &cs).unwrap().entry.id);
    }
    ids
}

fn append_and_get<S: ChangesetLog>(store: &S) {
    let r = repo("log");
    let cs = changeset(&[], "root");
    let appended = store.append(&r, &cs).unwrap();
    assert!(appended.is_new);
    assert_eq!(
        appended.entry,
        LogEntry {
            seq: 1,
            id: cs.id()
        }
    );
    assert!(store.contains(&r, &cs.id()).unwrap());
    assert_eq!(store.get(&r, &cs.id()).unwrap(), Some(cs));
}

fn appends_are_idempotent<S: ChangesetLog>(store: &S) {
    let r = repo("log");
    let root = changeset(&[], "root");
    let first = store.append(&r, &root).unwrap();
    let again = store.append(&r, &root).unwrap();
    assert!(first.is_new);
    assert!(!again.is_new);
    assert_eq!(first.entry, again.entry);

    // A later changeset is unaffected by the repeated append.
    let child = changeset(&[root.id()], "child");
    assert_eq!(store.append(&r, &child).unwrap().entry.seq, 2);
    store.append(&r, &root).unwrap();
    assert_eq!(store.scan(&r, 0, 100).unwrap().len(), 2);
}

fn sequence_numbers_and_scan<S: ChangesetLog>(store: &S) {
    let r = repo("log");
    assert!(store.scan(&r, 0, 10).unwrap().is_empty());
    let ids = append_chain(store, &r, 5);

    let all = store.scan(&r, 0, 100).unwrap();
    let seqs: Vec<u64> = all.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, [1, 2, 3, 4, 5]);
    let scanned: Vec<ChangesetId> = all.iter().map(|e| e.id).collect();
    assert_eq!(scanned, ids);

    let page = store.scan(&r, 2, 2).unwrap();
    assert_eq!(page.iter().map(|e| e.seq).collect::<Vec<_>>(), [3, 4]);
    assert_eq!(store.scan(&r, 4, 10).unwrap().len(), 1);
    assert!(store.scan(&r, 5, 10).unwrap().is_empty());
    assert!(store.scan(&r, 100, 10).unwrap().is_empty());
    assert!(store.scan(&r, 0, 0).unwrap().is_empty());
}

fn missing_parents_are_rejected<S: ChangesetLog>(store: &S) {
    let r = repo("log");
    let unknown = cid(0xab);
    let orphan = changeset(&[unknown], "orphan");
    let err = store.append(&r, &orphan).unwrap_err();
    assert!(
        matches!(err, StoreError::MissingParent(p) if p == unknown),
        "{err}"
    );
    assert!(!store.contains(&r, &orphan.id()).unwrap());
    assert!(store.scan(&r, 0, 10).unwrap().is_empty());

    // A rejected append must not use up a sequence number.
    let root = changeset(&[], "root");
    assert_eq!(store.append(&r, &root).unwrap().entry.seq, 1);

    // One missing parent among present ones is still a rejection.
    let mixed = changeset(&[root.id(), unknown], "mixed");
    assert!(matches!(
        store.append(&r, &mixed),
        Err(StoreError::MissingParent(_))
    ));
    assert_eq!(store.scan(&r, 0, 10).unwrap().len(), 1);
}

fn merge_changesets<S: ChangesetLog>(store: &S) {
    let r = repo("log");
    let a = changeset(&[], "a");
    let b = changeset(&[], "b");
    store.append(&r, &a).unwrap();
    store.append(&r, &b).unwrap();
    let merge = changeset(&[b.id(), a.id()], "merge");
    let appended = store.append(&r, &merge).unwrap();
    assert_eq!(appended.entry.seq, 3);
    let got = store.get(&r, &merge.id()).unwrap().unwrap();
    assert_eq!(got.parents(), [b.id(), a.id()], "parent order is kept");
}

fn logs_are_isolated_by_repo<S: ChangesetLog>(store: &S) {
    let (a, b) = (repo("repo-a"), repo("repo-b"));
    let root = changeset(&[], "root");
    let child = changeset(&[root.id()], "child");
    store.append(&a, &root).unwrap();
    store.append(&a, &child).unwrap();

    assert!(!store.contains(&b, &root.id()).unwrap());
    assert!(store.get(&b, &root.id()).unwrap().is_none());
    assert!(store.scan(&b, 0, 10).unwrap().is_empty());
    // A parent in another repository does not count.
    assert!(matches!(
        store.append(&b, &child),
        Err(StoreError::MissingParent(_))
    ));

    // Each repository numbers its own log from 1.
    let appended = store.append(&b, &root).unwrap();
    assert!(appended.is_new);
    assert_eq!(appended.entry.seq, 1);
    assert_eq!(store.scan(&a, 0, 10).unwrap().len(), 2);
    assert_eq!(store.scan(&b, 0, 10).unwrap().len(), 1);
}

fn missing_changesets<S: ChangesetLog>(store: &S) {
    let r = repo("log");
    assert!(store.get(&r, &cid(1)).unwrap().is_none());
    assert!(!store.contains(&r, &cid(1)).unwrap());
}

fn concurrent_distinct_appends<S: ChangesetLog + 'static>(store: Arc<S>) {
    let r = repo("log");
    let root = changeset(&[], "root");
    store.append(&r, &root).unwrap();
    let root_id = root.id();

    let handles: Vec<_> = (0..THREADS)
        .map(|t| {
            let store = Arc::clone(&store);
            let r = r.clone();
            thread::spawn(move || {
                for i in 0..10 {
                    let cs = changeset(&[root_id], &format!("t{t} i{i}"));
                    let appended = store.append(&r, &cs).unwrap();
                    assert!(appended.is_new);
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }

    let all = store.scan(&r, 0, 10_000).unwrap();
    assert_eq!(all.len(), 1 + THREADS * 10);
    // Sequence numbers are exactly 1..=N with no gaps or repeats.
    let seqs: Vec<u64> = all.iter().map(|e| e.seq).collect();
    assert_eq!(seqs, (1..=all.len() as u64).collect::<Vec<_>>());
    let mut ids: Vec<ChangesetId> = all.iter().map(|e| e.id).collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), all.len(), "every changeset appears once");
    for e in &all {
        assert!(store.contains(&r, &e.id).unwrap());
    }
}

fn concurrent_identical_appends<S: ChangesetLog + 'static>(store: Arc<S>) {
    let r = repo("log");
    let cs = changeset(&[], "everyone appends me");
    let handles: Vec<_> = (0..THREADS)
        .map(|_| {
            let store = Arc::clone(&store);
            let r = r.clone();
            let cs = cs.clone();
            thread::spawn(move || store.append(&r, &cs).unwrap())
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();

    assert_eq!(results.iter().filter(|a| a.is_new).count(), 1);
    assert!(results.iter().all(|a| a.entry == results[0].entry));
    assert_eq!(results[0].entry.seq, 1);
    assert_eq!(store.scan(&r, 0, 100).unwrap().len(), 1);
}

// ---------------------------------------------------------------------------
// Ancestry index

/// Run every ancestry-index check against fresh stores from `make`.
pub fn ancestry_index<S: ChangesetLog + AncestryIndex + 'static>(make: impl Fn() -> S) {
    generation_numbers(&make());
    parents_keep_their_order(&make());
    unknown_changesets_have_no_ancestry(&make());
    ancestry_is_stable_under_reappend(&make());
    ancestry_is_isolated_by_repo(&make());
}

fn generation_numbers<S: ChangesetLog + AncestryIndex>(store: &S) {
    let r = repo("ancestry");

    // A chain counts up from 1.
    let chain = append_chain(store, &r, 5);
    for (i, id) in chain.iter().enumerate() {
        assert_eq!(store.generation(&r, id).unwrap(), Some(i as u64 + 1));
    }

    // A diamond: root, two children, and a merge of them.
    let root = changeset(&[], "diamond root");
    let left = changeset(&[root.id()], "diamond left");
    let right = changeset(&[root.id()], "diamond right");
    let merge = changeset(&[left.id(), right.id()], "diamond merge");
    for cs in [&root, &left, &right, &merge] {
        store.append(&r, cs).unwrap();
    }
    let gens: Vec<_> = [&root, &left, &right, &merge]
        .iter()
        .map(|cs| store.generation(&r, &cs.id()).unwrap())
        .collect();
    assert_eq!(gens, [Some(1), Some(2), Some(2), Some(3)]);

    // A merge takes the larger parent generation, whichever order they are in.
    let short = changeset(&[], "unrelated root");
    store.append(&r, &short).unwrap();
    let deep = *chain.last().unwrap();
    for (tag, parents) in [
        ("merge short first", [short.id(), deep]),
        ("merge deep first", [deep, short.id()]),
    ] {
        let m = changeset(&parents, tag);
        store.append(&r, &m).unwrap();
        assert_eq!(store.generation(&r, &m.id()).unwrap(), Some(6), "{tag}");
    }
}

fn parents_keep_their_order<S: ChangesetLog + AncestryIndex>(store: &S) {
    let r = repo("ancestry");
    let a = changeset(&[], "a");
    let b = changeset(&[], "b");
    store.append(&r, &a).unwrap();
    store.append(&r, &b).unwrap();
    assert_eq!(store.parents(&r, &a.id()).unwrap(), Some(vec![]));

    for (tag, parents) in [("ab", [a.id(), b.id()]), ("ba", [b.id(), a.id()])] {
        let m = changeset(&parents, tag);
        store.append(&r, &m).unwrap();
        assert_eq!(store.parents(&r, &m.id()).unwrap(), Some(parents.to_vec()));
    }
}

fn unknown_changesets_have_no_ancestry<S: AncestryIndex>(store: &S) {
    let r = repo("ancestry");
    assert_eq!(store.generation(&r, &cid(7)).unwrap(), None);
    assert_eq!(store.parents(&r, &cid(7)).unwrap(), None);
}

fn ancestry_is_stable_under_reappend<S: ChangesetLog + AncestryIndex>(store: &S) {
    let r = repo("ancestry");
    let ids = append_chain(store, &r, 3);
    let before: Vec<_> = ids
        .iter()
        .map(|id| {
            (
                store.generation(&r, id).unwrap(),
                store.parents(&r, id).unwrap(),
            )
        })
        .collect();
    for id in &ids {
        let cs = store.get(&r, id).unwrap().unwrap();
        store.append(&r, &cs).unwrap();
    }
    let after: Vec<_> = ids
        .iter()
        .map(|id| {
            (
                store.generation(&r, id).unwrap(),
                store.parents(&r, id).unwrap(),
            )
        })
        .collect();
    assert_eq!(before, after);
}

fn ancestry_is_isolated_by_repo<S: ChangesetLog + AncestryIndex>(store: &S) {
    let (a, b) = (repo("repo-a"), repo("repo-b"));
    let root = changeset(&[], "root");
    store.append(&a, &root).unwrap();
    assert_eq!(store.generation(&a, &root.id()).unwrap(), Some(1));
    assert_eq!(store.generation(&b, &root.id()).unwrap(), None);
    assert_eq!(store.parents(&b, &root.id()).unwrap(), None);
}

// ---------------------------------------------------------------------------
// Ref stores

/// Run every ref store check against fresh stores from `make`.
pub fn ref_store<S: RefStore + 'static>(make: impl Fn() -> S) {
    create_update_delete(&make());
    compare_and_swap_mismatches(&make());
    unchanged_swaps(&make());
    listing_is_sorted(&make());
    refs_are_isolated_by_repo(&make());
    update_log(&make());
    concurrent_create_race(Arc::new(make()));
    concurrent_moves_form_a_chain(Arc::new(make()));
}

fn create_update_delete<S: RefStore>(store: &S) {
    let r = repo("refs");
    let main = ref_name("main");
    assert_eq!(store.get(&r, &main).unwrap(), None);
    assert!(store.list(&r).unwrap().is_empty());

    assert_eq!(
        store
            .compare_and_swap(&r, &main, None, Some(cid(1)))
            .unwrap(),
        CasOutcome::Updated { seq: 1 }
    );
    assert_eq!(store.get(&r, &main).unwrap(), Some(cid(1)));
    assert_eq!(store.list(&r).unwrap(), [(main.clone(), cid(1))]);

    assert_eq!(
        store
            .compare_and_swap(&r, &main, Some(cid(1)), Some(cid(2)))
            .unwrap(),
        CasOutcome::Updated { seq: 2 }
    );
    assert_eq!(store.get(&r, &main).unwrap(), Some(cid(2)));

    assert_eq!(
        store
            .compare_and_swap(&r, &main, Some(cid(2)), None)
            .unwrap(),
        CasOutcome::Updated { seq: 3 }
    );
    assert_eq!(store.get(&r, &main).unwrap(), None);
    assert!(store.list(&r).unwrap().is_empty());

    // A deleted ref can be created again.
    assert_eq!(
        store
            .compare_and_swap(&r, &main, None, Some(cid(3)))
            .unwrap(),
        CasOutcome::Updated { seq: 4 }
    );
    assert_eq!(store.get(&r, &main).unwrap(), Some(cid(3)));
}

fn compare_and_swap_mismatches<S: RefStore>(store: &S) {
    let r = repo("refs");
    let main = ref_name("main");
    store
        .compare_and_swap(&r, &main, None, Some(cid(1)))
        .unwrap();

    // Creating a ref that exists.
    assert_eq!(
        store
            .compare_and_swap(&r, &main, None, Some(cid(2)))
            .unwrap(),
        CasOutcome::Mismatch {
            current: Some(cid(1))
        }
    );
    // Wrong expected value.
    assert_eq!(
        store
            .compare_and_swap(&r, &main, Some(cid(9)), Some(cid(2)))
            .unwrap(),
        CasOutcome::Mismatch {
            current: Some(cid(1))
        }
    );
    // Deleting with the wrong expected value.
    assert_eq!(
        store
            .compare_and_swap(&r, &main, Some(cid(9)), None)
            .unwrap(),
        CasOutcome::Mismatch {
            current: Some(cid(1))
        }
    );
    // Updating or deleting a ref that does not exist.
    let other = ref_name("other");
    assert_eq!(
        store
            .compare_and_swap(&r, &other, Some(cid(1)), Some(cid(2)))
            .unwrap(),
        CasOutcome::Mismatch { current: None }
    );
    assert_eq!(
        store
            .compare_and_swap(&r, &other, Some(cid(1)), None)
            .unwrap(),
        CasOutcome::Mismatch { current: None }
    );

    // None of that changed anything.
    assert_eq!(store.get(&r, &main).unwrap(), Some(cid(1)));
    assert_eq!(store.get(&r, &other).unwrap(), None);
    assert_eq!(store.ref_updates(&r, 0, 100).unwrap().len(), 1);
}

fn unchanged_swaps<S: RefStore>(store: &S) {
    let r = repo("refs");
    let main = ref_name("main");
    // Absent to absent.
    assert_eq!(
        store.compare_and_swap(&r, &main, None, None).unwrap(),
        CasOutcome::Unchanged
    );
    store
        .compare_and_swap(&r, &main, None, Some(cid(1)))
        .unwrap();
    // Present to the same value.
    assert_eq!(
        store
            .compare_and_swap(&r, &main, Some(cid(1)), Some(cid(1)))
            .unwrap(),
        CasOutcome::Unchanged
    );
    // Expecting absent but present, wanting absent.
    assert_eq!(
        store.compare_and_swap(&r, &main, None, None).unwrap(),
        CasOutcome::Mismatch {
            current: Some(cid(1))
        }
    );
    assert_eq!(
        store.ref_updates(&r, 0, 100).unwrap().len(),
        1,
        "no log entry"
    );
}

fn listing_is_sorted<S: RefStore>(store: &S) {
    let r = repo("refs");
    for (i, name) in ["release/2", "main", "release/1", "dev"].iter().enumerate() {
        store
            .compare_and_swap(&r, &ref_name(name), None, Some(cid(i as u8 + 1)))
            .unwrap();
    }
    let names: Vec<String> = store
        .list(&r)
        .unwrap()
        .into_iter()
        .map(|(n, _)| n.to_string())
        .collect();
    assert_eq!(names, ["dev", "main", "release/1", "release/2"]);
}

fn refs_are_isolated_by_repo<S: RefStore>(store: &S) {
    let (a, b) = (repo("repo-a"), repo("repo-b"));
    let main = ref_name("main");
    store
        .compare_and_swap(&a, &main, None, Some(cid(1)))
        .unwrap();
    assert_eq!(store.get(&b, &main).unwrap(), None);
    assert!(store.list(&b).unwrap().is_empty());
    assert!(store.ref_updates(&b, 0, 10).unwrap().is_empty());

    // The other repository creates its own `main`, and numbers its own log.
    assert_eq!(
        store
            .compare_and_swap(&b, &main, None, Some(cid(2)))
            .unwrap(),
        CasOutcome::Updated { seq: 1 }
    );
    assert_eq!(store.get(&a, &main).unwrap(), Some(cid(1)));
    assert_eq!(store.get(&b, &main).unwrap(), Some(cid(2)));
}

fn update_log<S: RefStore>(store: &S) {
    let r = repo("refs");
    let (main, dev) = (ref_name("main"), ref_name("dev"));
    store
        .compare_and_swap(&r, &main, None, Some(cid(1)))
        .unwrap();
    store
        .compare_and_swap(&r, &dev, None, Some(cid(2)))
        .unwrap();
    store
        .compare_and_swap(&r, &main, Some(cid(1)), Some(cid(3)))
        .unwrap();
    store
        .compare_and_swap(&r, &dev, Some(cid(2)), None)
        .unwrap();
    // Failed and no-op swaps leave no trace.
    store
        .compare_and_swap(&r, &main, Some(cid(9)), Some(cid(4)))
        .unwrap();
    store
        .compare_and_swap(&r, &main, Some(cid(3)), Some(cid(3)))
        .unwrap();

    let log = store.ref_updates(&r, 0, 100).unwrap();
    let summary: Vec<(u64, &str, Option<ChangesetId>, Option<ChangesetId>)> = log
        .iter()
        .map(|u| (u.seq, u.name.as_str(), u.old, u.new))
        .collect();
    assert_eq!(
        summary,
        [
            (1, "main", None, Some(cid(1))),
            (2, "dev", None, Some(cid(2))),
            (3, "main", Some(cid(1)), Some(cid(3))),
            (4, "dev", Some(cid(2)), None),
        ]
    );

    let page = store.ref_updates(&r, 1, 2).unwrap();
    assert_eq!(page.iter().map(|u| u.seq).collect::<Vec<_>>(), [2, 3]);
    assert!(store.ref_updates(&r, 4, 10).unwrap().is_empty());
    assert!(store.ref_updates(&r, 0, 0).unwrap().is_empty());
}

fn concurrent_create_race<S: RefStore + 'static>(store: Arc<S>) {
    let r = repo("refs");
    let main = ref_name("main");
    let handles: Vec<_> = (0..THREADS)
        .map(|t| {
            let store = Arc::clone(&store);
            let (r, main) = (r.clone(), main.clone());
            thread::spawn(move || {
                let id = cid(t as u8 + 1);
                (
                    id,
                    store.compare_and_swap(&r, &main, None, Some(id)).unwrap(),
                )
            })
        })
        .collect();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();

    let winners: Vec<_> = results
        .iter()
        .filter(|(_, outcome)| matches!(outcome, CasOutcome::Updated { .. }))
        .collect();
    assert_eq!(winners.len(), 1, "exactly one creator wins: {results:?}");
    let winner = winners[0].0;
    for (_, outcome) in &results {
        match outcome {
            CasOutcome::Updated { seq } => assert_eq!(*seq, 1),
            CasOutcome::Mismatch { current } => assert_eq!(*current, Some(winner)),
            CasOutcome::Unchanged => panic!("unexpected Unchanged"),
        }
    }
    assert_eq!(store.get(&r, &main).unwrap(), Some(winner));
    assert_eq!(store.ref_updates(&r, 0, 100).unwrap().len(), 1);
}

fn concurrent_moves_form_a_chain<S: RefStore + 'static>(store: Arc<S>) {
    let r = repo("refs");
    let main = ref_name("main");
    store
        .compare_and_swap(&r, &main, None, Some(cid(0)))
        .unwrap();

    const MOVES: usize = 10;
    let handles: Vec<_> = (0..THREADS)
        .map(|t| {
            let store = Arc::clone(&store);
            let (r, main) = (r.clone(), main.clone());
            thread::spawn(move || {
                for i in 0..MOVES {
                    let mut new = [0u8; 32];
                    new[0] = t as u8 + 1;
                    new[1] = i as u8 + 1;
                    let new = ChangesetId::from_bytes(new);
                    // Retry until this move lands on top of the current value.
                    loop {
                        let current = store.get(&r, &main).unwrap();
                        match store
                            .compare_and_swap(&r, &main, current, Some(new))
                            .unwrap()
                        {
                            CasOutcome::Updated { .. } => break,
                            CasOutcome::Mismatch { .. } => continue,
                            CasOutcome::Unchanged => panic!("unexpected Unchanged"),
                        }
                    }
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }

    // Every move happened exactly once, and the log is a single chain: each
    // update started from where the previous one ended.
    let log = store.ref_updates(&r, 0, 10_000).unwrap();
    assert_eq!(log.len(), 1 + THREADS * MOVES);
    assert_eq!(log[0].old, None);
    for pair in log.windows(2) {
        assert_eq!(pair[1].seq, pair[0].seq + 1);
        assert_eq!(pair[1].old, pair[0].new, "history is linear");
    }
    assert_eq!(store.get(&r, &main).unwrap(), log.last().unwrap().new);
}

// ---------------------------------------------------------------------------
// Derived-data stores

/// Run every derived-data check against fresh stores from `make`.
pub fn derived_store<S: DerivedStore + 'static>(make: impl Fn() -> S) {
    derived_round_trip(&make());
    derived_keys_are_independent(&make());
    derived_overwrite(&make());
    derived_is_isolated_by_repo(&make());
    derived_rejects_bad_kinds(&make());
    concurrent_derived_writes(Arc::new(make()));
}

fn derived_round_trip<S: DerivedStore>(store: &S) {
    let r = repo("derived");
    assert_eq!(store.get(&r, "blame", 1, &cid(1)).unwrap(), None);
    for value in [Vec::new(), b"value".to_vec(), noise(1 << 20)] {
        store.put(&r, "blame", 1, &cid(1), &value).unwrap();
        assert_eq!(store.get(&r, "blame", 1, &cid(1)).unwrap(), Some(value));
    }
}

fn derived_keys_are_independent<S: DerivedStore>(store: &S) {
    let r = repo("derived");
    store.put(&r, "blame", 1, &cid(1), b"blame v1 c1").unwrap();
    store.put(&r, "blame", 2, &cid(1), b"blame v2 c1").unwrap();
    store
        .put(&r, "history", 1, &cid(1), b"history v1 c1")
        .unwrap();
    store.put(&r, "blame", 1, &cid(2), b"blame v1 c2").unwrap();

    let get = |kind: &str, version: u32, id: u8| store.get(&r, kind, version, &cid(id)).unwrap();
    assert_eq!(get("blame", 1, 1).as_deref(), Some(&b"blame v1 c1"[..]));
    assert_eq!(get("blame", 2, 1).as_deref(), Some(&b"blame v2 c1"[..]));
    assert_eq!(get("history", 1, 1).as_deref(), Some(&b"history v1 c1"[..]));
    assert_eq!(get("blame", 1, 2).as_deref(), Some(&b"blame v1 c2"[..]));
    assert_eq!(get("blame", 3, 1), None);
    assert_eq!(get("history", 1, 2), None);
}

fn derived_overwrite<S: DerivedStore>(store: &S) {
    let r = repo("derived");
    store.put(&r, "blame", 1, &cid(1), b"first").unwrap();
    store.put(&r, "blame", 1, &cid(1), b"second").unwrap();
    assert_eq!(
        store.get(&r, "blame", 1, &cid(1)).unwrap().as_deref(),
        Some(&b"second"[..])
    );
}

fn derived_is_isolated_by_repo<S: DerivedStore>(store: &S) {
    let (a, b) = (repo("repo-a"), repo("repo-b"));
    store.put(&a, "blame", 1, &cid(1), b"in a").unwrap();
    assert_eq!(store.get(&b, "blame", 1, &cid(1)).unwrap(), None);
}

fn derived_rejects_bad_kinds<S: DerivedStore>(store: &S) {
    let r = repo("derived");
    for bad in ["", "Blame", "a/b", "a b", "-x", &"k".repeat(65)] {
        assert!(
            matches!(
                store.put(&r, bad, 1, &cid(1), b"x"),
                Err(StoreError::InvalidDerivedKind(_))
            ),
            "put {bad:?}"
        );
        assert!(
            matches!(
                store.get(&r, bad, 1, &cid(1)),
                Err(StoreError::InvalidDerivedKind(_))
            ),
            "get {bad:?}"
        );
    }
}

fn concurrent_derived_writes<S: DerivedStore + 'static>(store: Arc<S>) {
    let r = repo("derived");
    let handles: Vec<_> = (0..THREADS)
        .map(|t| {
            let store = Arc::clone(&store);
            let r = r.clone();
            thread::spawn(move || {
                for i in 0..20u8 {
                    let value = format!("t{t} i{i}");
                    store
                        .put(&r, "blame", 1, &cid(i + 1), value.as_bytes())
                        .unwrap();
                    // Own key: never contended.
                    store
                        .put(&r, "own", t as u32, &cid(i + 1), value.as_bytes())
                        .unwrap();
                }
            })
        })
        .collect();
    for h in handles {
        h.join().unwrap();
    }
    for t in 0..THREADS {
        for i in 0..20u8 {
            let expected = format!("t{t} i{i}");
            let got = store
                .get(&r, "own", t as u32, &cid(i + 1))
                .unwrap()
                .unwrap();
            assert_eq!(got, expected.as_bytes());
        }
    }
    // Contended keys hold one of the written values, whole.
    for i in 0..20u8 {
        let got = store.get(&r, "blame", 1, &cid(i + 1)).unwrap().unwrap();
        let text = String::from_utf8(got).unwrap();
        assert!(text.ends_with(&format!(" i{i}")), "{text}");
    }
}

// ---------------------------------------------------------------------------
// Tree stores

/// A tree with `n` file entries, distinct for each `tag`.
fn tree_with(n: usize, tag: &str) -> Tree {
    Tree::from_iter((0..n).map(|i| {
        (
            Name::new(&format!("file-{i:04}")).unwrap(),
            TreeEntry::File {
                blob: BlobId::of(format!("{tag} {i}").as_bytes()),
                mode: FileMode::Regular,
            },
        )
    }))
}

/// Run every tree store check against fresh stores from `make`.
pub fn tree_store<S: TreeStore + 'static>(make: impl Fn() -> S) {
    trees_round_trip(&make());
    trees_are_isolated_by_repo(&make());
    concurrent_tree_writes(Arc::new(make()));
}

fn trees_round_trip<S: TreeStore>(store: &S) {
    let r = repo("trees");
    let dir_entry = TreeEntry::Dir(tree_with(2, "sub").id());
    let mut mixed = tree_with(3, "mixed");
    mixed.insert(Name::new("dir").unwrap(), dir_entry);
    for tree in [
        Tree::new(),
        tree_with(1, "one"),
        mixed,
        tree_with(2000, "big"),
    ] {
        let id = store.put_tree(&r, &tree).unwrap();
        assert_eq!(id, tree.id());
        assert!(store.contains_tree(&r, &id).unwrap());
        assert_eq!(store.get_tree(&r, &id).unwrap(), Some(tree.clone()));
        // Writing again is a no-op.
        assert_eq!(store.put_tree(&r, &tree).unwrap(), id);
    }
    let missing = tree_with(1, "never stored").id();
    assert!(!store.contains_tree(&r, &missing).unwrap());
    assert_eq!(store.get_tree(&r, &missing).unwrap(), None);
}

fn trees_are_isolated_by_repo<S: TreeStore>(store: &S) {
    let (a, b) = (repo("repo-a"), repo("repo-b"));
    let tree = tree_with(3, "iso");
    let id = store.put_tree(&a, &tree).unwrap();
    assert!(store.contains_tree(&a, &id).unwrap());
    assert!(!store.contains_tree(&b, &id).unwrap());
    assert_eq!(store.get_tree(&b, &id).unwrap(), None);
}

fn concurrent_tree_writes<S: TreeStore + 'static>(store: Arc<S>) {
    let r = repo("trees");
    let handles: Vec<_> = (0..THREADS)
        .map(|t| {
            let store = Arc::clone(&store);
            let r = r.clone();
            thread::spawn(move || {
                // Everyone writes the same tree, plus one of their own.
                let shared = store.put_tree(&r, &tree_with(50, "shared")).unwrap();
                let own = store
                    .put_tree(&r, &tree_with(5, &format!("own {t}")))
                    .unwrap();
                (shared, own)
            })
        })
        .collect();
    let ids: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    for (t, (shared, own)) in ids.iter().enumerate() {
        assert_eq!(*shared, tree_with(50, "shared").id());
        assert_eq!(
            store.get_tree(&r, own).unwrap(),
            Some(tree_with(5, &format!("own {t}")))
        );
    }
}

/// Placements: idempotent, kept apart by repository and object kind, and
/// complete under concurrent writers.
pub fn placement_store<S: crate::PlacementStore + 'static>(make: impl Fn() -> S) {
    placements_are_a_set(&make());
    placements_are_isolated(&make());
    concurrent_placements_lose_nothing(Arc::new(make()));
}

fn place(kind: crate::ObjectKind, id: u8, path: &str) -> crate::Placement {
    crate::Placement {
        kind,
        id: [id; 32],
        path: path.to_owned(),
    }
}

fn sorted(mut v: Vec<String>) -> Vec<String> {
    v.sort();
    v
}

fn placements_are_a_set<S: crate::PlacementStore>(store: &S) {
    use crate::ObjectKind::{Blob, Tree};
    let r = repo("places");
    assert!(store.placements(&r, Blob, &[1; 32]).unwrap().is_empty());
    store.add_placements(&r, &[]).unwrap();
    store
        .add_placements(
            &r,
            &[
                place(Blob, 1, "a/x"),
                place(Blob, 1, "b/x"),
                place(Blob, 1, "a/x"),
                place(Tree, 1, ""),
                place(Tree, 2, "a"),
            ],
        )
        .unwrap();
    // Again: nothing changes.
    store
        .add_placements(&r, &[place(Blob, 1, "b/x"), place(Tree, 1, "")])
        .unwrap();
    assert_eq!(
        sorted(store.placements(&r, Blob, &[1; 32]).unwrap()),
        vec!["a/x", "b/x"]
    );
    assert_eq!(store.placements(&r, Tree, &[1; 32]).unwrap(), vec![""]);
    assert_eq!(store.placements(&r, Tree, &[2; 32]).unwrap(), vec!["a"]);
    assert!(store.placements(&r, Blob, &[2; 32]).unwrap().is_empty());
}

fn placements_are_isolated<S: crate::PlacementStore>(store: &S) {
    use crate::ObjectKind::Blob;
    let (a, b) = (repo("place-a"), repo("place-b"));
    store
        .add_placements(&a, &[place(Blob, 9, "only/a")])
        .unwrap();
    assert_eq!(
        store.placements(&a, Blob, &[9; 32]).unwrap(),
        vec!["only/a"]
    );
    assert!(store.placements(&b, Blob, &[9; 32]).unwrap().is_empty());
}

fn concurrent_placements_lose_nothing<S: crate::PlacementStore + 'static>(store: Arc<S>) {
    use crate::ObjectKind::Blob;
    let r = repo("place-race");
    let threads: Vec<_> = (0..8)
        .map(|t| {
            let (store, r) = (Arc::clone(&store), r.clone());
            std::thread::spawn(move || {
                for i in 0..25 {
                    // Everyone adds a path of their own to the same object.
                    store
                        .add_placements(&r, &[place(Blob, 5, &format!("t{t}/f{i}"))])
                        .unwrap();
                }
            })
        })
        .collect();
    for t in threads {
        t.join().unwrap();
    }
    assert_eq!(store.placements(&r, Blob, &[5; 32]).unwrap().len(), 8 * 25);
}

// ---------------------------------------------------------------------------
// Garbage collection support

/// `put_frames` stores every blob, idempotently, mixed with ones already there.
pub fn blob_batches<S: BlobStore + 'static>(make: impl Fn() -> S) {
    let store = make();
    let r = repo("batches");
    let frames: Vec<(BlobId, Vec<u8>)> = (0..40)
        .map(|i| {
            let b = blob(format!("batched blob {i}").into_bytes());
            (b.id(), frame::encode(b.content()).unwrap())
        })
        .collect();
    store.put_frames(&r, &[]).unwrap();
    // Some already stored, then all.
    store.put_frames(&r, &frames[..10]).unwrap();
    store.put_frames(&r, &frames).unwrap();
    store.put_frames(&r, &frames).unwrap();
    for (id, frame) in &frames {
        assert!(store.contains(&r, id).unwrap());
        assert_eq!(
            store.get_frame(&r, id).unwrap().as_deref(),
            Some(frame.as_slice())
        );
        assert!(store.get(&r, id).unwrap().is_some());
    }
    // Repositories stay separate.
    assert!(
        !store
            .contains(&repo("batches-other"), &frames[0].0)
            .unwrap()
    );
}

/// Blob stores that can sweep: listing in ID order with times, renewal on
/// store, and deletion.
pub fn blob_sweep<S: BlobStore + 'static>(make: impl Fn() -> S) {
    let store = make();
    assert!(store.can_sweep());
    let r = repo("sweep");
    let blobs: Vec<Blob> = (0..5)
        .map(|i| blob(format!("blob {i}").into_bytes()))
        .collect();
    let mut ids: Vec<BlobId> = blobs.iter().map(|b| store.put(&r, b).unwrap()).collect();
    ids.sort_by_key(|id| *id.as_bytes());

    // Everything is listed once, in ID order, in pages.
    let mut seen = Vec::new();
    let mut after: Option<BlobId> = None;
    loop {
        let page = store.list_blobs(&r, after.as_ref(), 2).unwrap();
        if page.is_empty() {
            break;
        }
        assert!(page.len() <= 2);
        after = Some(page.last().unwrap().id);
        seen.extend(page);
    }
    assert_eq!(seen.iter().map(|e| e.id).collect::<Vec<_>>(), ids);
    let now = crate::unix_now();
    for entry in &seen {
        assert!(entry.size > 0);
        assert!(
            entry.stored_at <= now && entry.stored_at + 60 >= now,
            "{entry:?}"
        );
    }
    // Another repository has none of them.
    assert!(
        store
            .list_blobs(&repo("elsewhere"), None, 10)
            .unwrap()
            .is_empty()
    );

    // Deleting removes one, once.
    assert!(store.delete_blob(&r, &ids[0]).unwrap());
    assert!(!store.delete_blob(&r, &ids[0]).unwrap());
    assert!(!store.contains(&r, &ids[0]).unwrap());
    assert!(store.contains(&r, &ids[1]).unwrap());
    assert_eq!(store.list_blobs(&r, None, 100).unwrap().len(), 4);
    // Storing it again brings it back.
    let again = blobs.iter().find(|b| b.id() == ids[0]).unwrap();
    store.put(&r, again).unwrap();
    assert!(store.contains(&r, &ids[0]).unwrap());
    // Touching something absent is not an error.
    store.touch(&r, &BlobId::of(b"never stored")).unwrap();
}

/// Metadata stores that can reclaim changesets and trees.
pub fn reclaim<S: ChangesetLog + AncestryIndex + TreeStore + crate::Reclaim + 'static>(
    make: impl Fn() -> S,
) {
    let store = make();
    let r = repo("reclaim");
    let a = changeset(&[], "a");
    let b = changeset(&[a.id()], "b");
    let c = changeset(&[b.id()], "c");
    for cs in [&a, &b, &c] {
        store.append(&r, cs).unwrap();
    }

    let ages = store.changeset_ages(&r, 0, 10).unwrap();
    assert_eq!(
        ages.iter().map(|(e, _)| (e.seq, e.id)).collect::<Vec<_>>(),
        vec![(1, a.id()), (2, b.id()), (3, c.id())]
    );
    let now = crate::unix_now();
    assert!(ages.iter().all(|(_, t)| *t <= now && *t + 60 >= now));
    assert_eq!(store.changeset_ages(&r, 1, 1).unwrap()[0].0.id, b.id());

    // Removing the newest leaves the others intact and the log has a gap,
    // and a changeset appended later does not take the removed position.
    assert_eq!(store.delete_changesets(&r, &[c.id()]).unwrap(), 1);
    assert_eq!(store.delete_changesets(&r, &[c.id()]).unwrap(), 0);
    assert!(!store.contains(&r, &c.id()).unwrap());
    assert_eq!(store.generation(&r, &c.id()).unwrap(), None);
    assert_eq!(store.parents(&r, &c.id()).unwrap(), None);
    assert!(store.contains(&r, &b.id()).unwrap());
    let d = changeset(&[b.id()], "d");
    let appended = store.append(&r, &d).unwrap();
    assert_eq!(
        appended.entry.seq, 4,
        "a collected position is never reused"
    );
    let scanned: Vec<_> = store
        .scan(&r, 0, 10)
        .unwrap()
        .iter()
        .map(|e| e.seq)
        .collect();
    assert_eq!(scanned, vec![1, 2, 4]);

    // Trees: listed in ID order with a time, and removable.
    let trees: Vec<Tree> = (1..=4).map(|i| tree_with(i, "reclaim")).collect();
    let mut ids: Vec<_> = trees
        .iter()
        .map(|t| store.put_tree(&r, t).unwrap())
        .collect();
    ids.sort_by_key(|id| *id.as_bytes());
    let mut seen = Vec::new();
    let mut after = None;
    loop {
        let page = store.list_trees(&r, after.as_ref(), 3).unwrap();
        if page.is_empty() {
            break;
        }
        after = Some(page.last().unwrap().0);
        seen.extend(page);
    }
    assert_eq!(seen.iter().map(|(id, _)| *id).collect::<Vec<_>>(), ids);
    assert!(seen.iter().all(|(_, t)| *t <= now + 5 && *t + 60 >= now));
    assert_eq!(store.delete_trees(&r, &ids[..2]).unwrap(), 2);
    assert_eq!(store.delete_trees(&r, &ids[..2]).unwrap(), 0);
    assert!(!store.contains_tree(&r, &ids[0]).unwrap());
    assert!(store.contains_tree(&r, &ids[3]).unwrap());
    assert_eq!(store.list_trees(&r, None, 10).unwrap().len(), 2);
    assert!(
        store
            .list_trees(&repo("other"), None, 10)
            .unwrap()
            .is_empty()
    );
}

// ---------------------------------------------------------------------------
// Git commit mapping

/// Run every git commit mapping check against a fresh store from `make`.
pub fn git_commit_map<S: GitCommitMap + 'static>(make: impl Fn() -> S) {
    let store = make();
    let r = repo("gitmap");
    let other = repo("gitmap-other");
    let sha1 = GitOid::from_bytes(&[0x11; 20]).unwrap();
    let sha1_other = GitOid::from_bytes(&[0x22; 20]).unwrap();
    let sha256 = GitOid::from_bytes(&[0x33; 32]).unwrap();
    let first = ChangesetId::from_bytes([1; 32]);
    let second = ChangesetId::from_bytes([2; 32]);

    assert_eq!(store.changeset_for_git_commit(&r, &sha1).unwrap(), None);
    assert_eq!(store.git_commit_for_changeset(&r, &first).unwrap(), None);

    store.record_git_commit(&r, sha1, first).unwrap();
    assert_eq!(
        store.changeset_for_git_commit(&r, &sha1).unwrap(),
        Some(first)
    );
    assert_eq!(
        store.git_commit_for_changeset(&r, &first).unwrap(),
        Some(sha1)
    );

    // Recording the same pair again is a no-op.
    store.record_git_commit(&r, sha1, first).unwrap();

    // A different changeset for an object ID that already has one is refused.
    let err = store.record_git_commit(&r, sha1, second).unwrap_err();
    match err {
        StoreError::GitMappingConflict { git, existing } => {
            assert_eq!(git, sha1);
            assert_eq!(existing, first);
        }
        other => panic!("expected a git mapping conflict, got {other}"),
    }
    assert_eq!(
        store.changeset_for_git_commit(&r, &sha1).unwrap(),
        Some(first)
    );

    // SHA-256 repositories map the same way.
    store.record_git_commit(&r, sha256, second).unwrap();
    assert_eq!(
        store.changeset_for_git_commit(&r, &sha256).unwrap(),
        Some(second)
    );
    assert_eq!(
        store.git_commit_for_changeset(&r, &second).unwrap(),
        Some(sha256)
    );

    // Two git commits may share a changeset; the reverse lookup returns one.
    store.record_git_commit(&r, sha1_other, first).unwrap();
    let back = store
        .git_commit_for_changeset(&r, &first)
        .unwrap()
        .expect("a commit");
    assert_eq!(back, sha1.min(sha1_other));

    // Repositories are isolated.
    assert_eq!(store.changeset_for_git_commit(&other, &sha1).unwrap(), None);
    assert_eq!(
        store.git_commit_for_changeset(&other, &first).unwrap(),
        None
    );
}
