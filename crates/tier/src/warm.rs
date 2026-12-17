//! A daemon's warm start (task 6.6, ADR 0044).
//!
//! A node that has just started, or whose disk was lost or trimmed, would send
//! every job's first reads up through the cache. Instead the daemon keeps a
//! short snapshot of the revisions its jobs have been reading (the most
//! recent root changesets, a few lines of text), writes it out periodically,
//! and on start reads it back and fetches those revisions' trees and blobs in
//! the background, so the first job finds them already here. A snapshot can
//! also be put on a node ahead of time, for example baked into its image.
//!
//! Warming only goes through the same reader as live requests, so it shares
//! their request coalescing and the upstream limits, never forces its own load
//! on the tier above, and gives up quietly while that tier is unavailable.

use std::collections::{HashSet, VecDeque};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use graftwood_client::ClientError;
use graftwood_core::{BlobId, Changeset, ChangesetId, RepoId, Tree, TreeEntry, TreeId};

use crate::handler::ObjectReader;

/// How soon to try again after warming was paused by an outage.
const RETRY_AFTER_PAUSE: Duration = Duration::from_secs(10);

const HEADER: &str = "graftwood-snapshot 1";

/// The revisions worth warming: most recent first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub roots: Vec<(RepoId, ChangesetId)>,
}

impl Snapshot {
    pub fn encode(&self) -> String {
        let mut text = format!("{HEADER}\n");
        for (repo, id) in &self.roots {
            text.push_str(&format!("{} {}\n", id.to_hex(), repo.as_str()));
        }
        text
    }

    /// Read a snapshot. Lines that cannot be understood are skipped and
    /// counted, never fatal: a damaged snapshot must not stop a daemon from
    /// starting. Returns the snapshot and how many lines were skipped.
    pub fn decode(text: &str) -> (Self, usize) {
        let mut lines = text.lines();
        if lines.next() != Some(HEADER) {
            return (Self::default(), usize::from(!text.is_empty()));
        }
        let (mut roots, mut skipped) = (Vec::new(), 0);
        for line in lines.filter(|l| !l.trim().is_empty()) {
            let parsed = line.split_once(' ').and_then(|(id, repo)| {
                Some((RepoId::new(repo).ok()?, ChangesetId::from_hex(id).ok()?))
            });
            match parsed {
                Some(root) => roots.push(root),
                None => skipped += 1,
            }
        }
        (Self { roots }, skipped)
    }

    /// Write atomically: a reader sees the old snapshot or the new one.
    pub fn write(&self, path: &Path) -> io::Result<()> {
        let temp = path.with_extension("tmp");
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(&temp, self.encode())?;
        std::fs::rename(&temp, path)
    }

    /// Read a snapshot file. A missing file is an empty snapshot.
    pub fn read(path: &Path) -> io::Result<(Self, usize)> {
        match std::fs::read(path) {
            Ok(bytes) => Ok(Self::decode(&String::from_utf8_lossy(&bytes))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((Self::default(), 0)),
            Err(e) => Err(e),
        }
    }
}

/// Remembers the revisions recently asked for, most recent first.
pub struct Recent {
    max: usize,
    roots: Mutex<VecDeque<(RepoId, ChangesetId)>>,
}

impl Recent {
    pub fn new(max: usize) -> Self {
        Self {
            max: max.max(1),
            roots: Mutex::new(VecDeque::new()),
        }
    }

    pub fn note(&self, repo: &RepoId, id: &ChangesetId) {
        let mut roots = self.roots.lock().unwrap();
        if roots.front().is_some_and(|(r, c)| r == repo && c == id) {
            return;
        }
        roots.retain(|(r, c)| !(r == repo && c == id));
        roots.push_front((repo.clone(), *id));
        roots.truncate(self.max);
    }

    pub fn snapshot(&self) -> Snapshot {
        Snapshot {
            roots: self.roots.lock().unwrap().iter().cloned().collect(),
        }
    }
}

/// An [`ObjectReader`] that notes which revisions are being read.
pub struct Recording<R> {
    inner: R,
    pub recent: Recent,
}

impl<R> Recording<R> {
    pub fn new(inner: R, keep: usize) -> Self {
        Self {
            inner,
            recent: Recent::new(keep),
        }
    }

    pub fn inner(&self) -> &R {
        &self.inner
    }
}

impl<R: ObjectReader> ObjectReader for Recording<R> {
    fn changeset(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<Changeset>, ClientError> {
        self.inner.changeset(repo, id)
    }

    fn root_tree(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Option<TreeId>, ClientError> {
        let found = self.inner.root_tree(repo, changeset)?;
        if found.is_some() {
            self.recent.note(repo, changeset);
        }
        Ok(found)
    }

    fn tree(&self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>, ClientError> {
        self.inner.tree(repo, id)
    }

    fn blob_frame(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Vec<u8>>, ClientError> {
        self.inner.blob_frame(repo, id)
    }
}

/// What a round of warming did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct WarmReport {
    pub roots: u64,
    pub trees: u64,
    pub blobs: u64,
    /// Bytes of blob frames fetched or confirmed present.
    pub blob_bytes: u64,
    /// Blobs left for later because the budget was spent.
    pub over_budget: u64,
    /// Roots that no longer exist upstream.
    pub missing: u64,
    /// Stopped early because the tier above was unavailable, or a stop was
    /// requested.
    pub interrupted: bool,
}

/// Fetch every tree of the given revisions, and their blobs until
/// `blob_budget` bytes of frames have been read. Everything goes through
/// `reader`, so what is already stored costs only a local read.
pub fn warm<R: ObjectReader>(
    reader: &R,
    roots: &[(RepoId, ChangesetId)],
    blob_budget: u64,
    stop: &AtomicBool,
) -> WarmReport {
    let mut report = WarmReport::default();
    let mut seen_trees: HashSet<(RepoId, TreeId)> = HashSet::new();
    let mut seen_blobs: HashSet<(RepoId, BlobId)> = HashSet::new();
    'roots: for (repo, changeset) in roots {
        if stop.load(Ordering::Relaxed) {
            report.interrupted = true;
            break;
        }
        let root = match reader.root_tree(repo, changeset) {
            Ok(Some(root)) => root,
            Ok(None) => {
                report.missing += 1;
                continue;
            }
            Err(e) => {
                tracing::warn!("warm start paused: {e}");
                report.interrupted = true;
                break;
            }
        };
        report.roots += 1;
        let mut pending = vec![root];
        while let Some(tree_id) = pending.pop() {
            if stop.load(Ordering::Relaxed) {
                report.interrupted = true;
                break 'roots;
            }
            if !seen_trees.insert((repo.clone(), tree_id)) {
                continue;
            }
            let tree = match reader.tree(repo, &tree_id) {
                Ok(Some(tree)) => tree,
                Ok(None) => continue,
                Err(e) => {
                    tracing::warn!("warm start paused: {e}");
                    report.interrupted = true;
                    break 'roots;
                }
            };
            report.trees += 1;
            for (_, entry) in tree.iter() {
                match entry {
                    TreeEntry::Dir(child) => pending.push(*child),
                    TreeEntry::File { blob, .. } => {
                        if !seen_blobs.insert((repo.clone(), *blob)) {
                            continue;
                        }
                        if report.blob_bytes >= blob_budget {
                            report.over_budget += 1;
                            continue;
                        }
                        match reader.blob_frame(repo, blob) {
                            Ok(Some(frame)) => {
                                report.blobs += 1;
                                report.blob_bytes += frame.len() as u64;
                            }
                            Ok(None) => {}
                            Err(e) => {
                                tracing::warn!("warm start paused: {e}");
                                report.interrupted = true;
                                break 'roots;
                            }
                        }
                    }
                }
            }
        }
    }
    report
}

/// What the warming thread has done.
#[derive(Default)]
pub struct WarmStats {
    pub rounds: AtomicU64,
    pub snapshots_written: AtomicU64,
    pub trees: AtomicU64,
    pub blobs: AtomicU64,
    pub interrupted_rounds: AtomicU64,
}

#[derive(Clone, Debug)]
pub struct WarmConfig {
    /// Where the snapshot is read at start and written to as it changes.
    pub snapshot: PathBuf,
    pub refresh: Duration,
    pub blob_budget: u64,
}

/// A background thread that warms from the snapshot, then keeps the snapshot
/// fresh and the store warm until stopped.
pub struct Warmer {
    stop: Arc<AtomicBool>,
    wake: Arc<(Mutex<()>, Condvar)>,
    thread: Option<JoinHandle<()>>,
    pub stats: Arc<WarmStats>,
}

impl Warmer {
    pub fn start<R: ObjectReader>(reader: Arc<Recording<R>>, config: WarmConfig) -> Self {
        let stop = Arc::new(AtomicBool::new(false));
        let wake = Arc::new((Mutex::new(()), Condvar::new()));
        let stats = Arc::new(WarmStats::default());
        let thread = {
            let (stop, wake, stats) = (Arc::clone(&stop), Arc::clone(&wake), Arc::clone(&stats));
            std::thread::Builder::new()
                .name("warm-start".into())
                .spawn(move || run(&reader, &config, &stop, &wake, &stats))
                .expect("a thread")
        };
        Self {
            stop,
            wake,
            thread: Some(thread),
            stats,
        }
    }

    /// Stop, writing the snapshot one last time.
    pub fn stop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        {
            let _guard = self.wake.0.lock().unwrap();
            self.wake.1.notify_all();
        }
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Warmer {
    fn drop(&mut self) {
        self.stop();
    }
}

fn run<R: ObjectReader>(
    reader: &Arc<Recording<R>>,
    config: &WarmConfig,
    stop: &AtomicBool,
    wake: &(Mutex<()>, Condvar),
    stats: &WarmStats,
) {
    match Snapshot::read(&config.snapshot) {
        Ok((snapshot, skipped)) => {
            if skipped > 0 {
                tracing::warn!(skipped, "some lines of the snapshot were not understood");
            }
            // Oldest first, so the most recent end up first in the recent list.
            for (repo, id) in snapshot.roots.iter().rev() {
                reader.recent.note(repo, id);
            }
        }
        Err(e) => tracing::warn!(
            "cannot read the snapshot {}: {e}",
            config.snapshot.display()
        ),
    }
    let mut written = None;
    loop {
        let snapshot = reader.recent.snapshot();
        let report = warm(&**reader, &snapshot.roots, config.blob_budget, stop);
        stats.rounds.fetch_add(1, Ordering::Relaxed);
        stats.trees.fetch_add(report.trees, Ordering::Relaxed);
        stats.blobs.fetch_add(report.blobs, Ordering::Relaxed);
        if report.interrupted {
            stats.interrupted_rounds.fetch_add(1, Ordering::Relaxed);
        }
        tracing::info!(
            roots = report.roots,
            trees = report.trees,
            blobs = report.blobs,
            over_budget = report.over_budget,
            interrupted = report.interrupted,
            "warm start round"
        );
        write_if_changed(reader, config, &mut written, stats);
        // Paused because the tier above was unavailable: try again soon, not
        // after a whole refresh interval.
        let pause = if report.interrupted && !stop.load(Ordering::SeqCst) {
            config.refresh.min(RETRY_AFTER_PAUSE)
        } else {
            config.refresh
        };
        let (lock, condvar) = wake;
        let guard = lock.lock().unwrap();
        if stop.load(Ordering::SeqCst) {
            break;
        }
        let _ = condvar.wait_timeout(guard, pause).unwrap();
        if stop.load(Ordering::SeqCst) {
            break;
        }
    }
    write_if_changed(reader, config, &mut written, stats);
}

fn write_if_changed<R>(
    reader: &Recording<R>,
    config: &WarmConfig,
    written: &mut Option<Snapshot>,
    stats: &WarmStats,
) {
    let snapshot = reader.recent.snapshot();
    if snapshot.roots.is_empty() || written.as_ref() == Some(&snapshot) {
        return;
    }
    match snapshot.write(&config.snapshot) {
        Ok(()) => {
            stats.snapshots_written.fetch_add(1, Ordering::Relaxed);
            *written = Some(snapshot);
        }
        Err(e) => tracing::warn!(
            "cannot write the snapshot {}: {e}",
            config.snapshot.display()
        ),
    }
}

impl<R: ObjectReader> ObjectReader for Arc<R> {
    fn changeset(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<Changeset>, ClientError> {
        (**self).changeset(repo, id)
    }

    fn root_tree(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Option<TreeId>, ClientError> {
        (**self).root_tree(repo, changeset)
    }

    fn tree(&self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>, ClientError> {
        (**self).tree(repo, id)
    }

    fn blob_frame(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Vec<u8>>, ClientError> {
        (**self).blob_frame(repo, id)
    }
}

impl<R: crate::metrics::Metered> crate::metrics::Metered for Recording<R> {
    fn report(&self, out: &mut crate::metrics::Prom) {
        self.inner.report(out);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo(n: &str) -> RepoId {
        RepoId::new(n).unwrap()
    }

    fn cs(n: u8) -> ChangesetId {
        ChangesetId::from_bytes([n; 32])
    }

    #[test]
    fn a_snapshot_round_trips() {
        let s = Snapshot {
            roots: vec![(repo("a"), cs(1)), (repo("b-2"), cs(2))],
        };
        assert_eq!(Snapshot::decode(&s.encode()), (s, 0));
        assert_eq!(
            Snapshot::decode(&Snapshot::default().encode()).0.roots,
            vec![]
        );
    }

    #[test]
    fn damage_is_skipped_and_counted_never_fatal() {
        let good = format!("{} proj\n", cs(7).to_hex());
        let text = format!(
            "{HEADER}\n{good}garbage\n\n{} \nzz proj\n{good}",
            cs(8).to_hex()
        );
        let (s, skipped) = Snapshot::decode(&text);
        assert_eq!(s.roots.len(), 2);
        assert_eq!(skipped, 3);
        for bad in [
            "",
            "nonsense",
            "graftwood-snapshot 2\nx y\n",
            "\u{0}\u{1}\u{2}",
        ] {
            let (s, _) = Snapshot::decode(bad);
            assert!(s.roots.is_empty(), "{bad:?}");
        }
    }

    #[test]
    fn files_are_written_atomically_and_a_missing_one_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deep/er/snapshot");
        assert_eq!(Snapshot::read(&path).unwrap(), (Snapshot::default(), 0));
        let s = Snapshot {
            roots: vec![(repo("a"), cs(1))],
        };
        s.write(&path).unwrap();
        assert_eq!(Snapshot::read(&path).unwrap().0, s);
        assert!(!path.with_extension("tmp").exists());
    }

    #[test]
    fn recent_is_most_recent_first_deduplicated_and_bounded() {
        let r = Recent::new(3);
        for n in [1, 2, 3, 1, 4] {
            r.note(&repo("a"), &cs(n));
        }
        let ids: Vec<ChangesetId> = r.snapshot().roots.into_iter().map(|(_, c)| c).collect();
        assert_eq!(ids, vec![cs(4), cs(1), cs(3)]);
        // The same changeset in another repository is another root.
        r.note(&repo("b"), &cs(4));
        assert_eq!(r.snapshot().roots.len(), 3);
        assert_eq!(r.snapshot().roots[0], (repo("b"), cs(4)));
    }
}
