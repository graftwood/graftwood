//! A blob store on the local filesystem.
//!
//! Layout, for repository `r` and a blob whose ID is `abcdef...` (64 hex
//! characters):
//!
//! ```text
//! <root>/r/blobs/ab/cdef...   the stored frame
//! <root>/r/tmp/               files being written
//! ```
//!
//! The first two hex characters fan blobs out over 256 directories so no
//! directory grows huge. Repository names are restricted to lowercase letters,
//! digits, `.`, `_` and `-` (ADR 0004), so they are always safe as directory
//! names, and IDs are hex, so no stored name can climb out of the root.
//!
//! A blob is written to a unique file in `tmp/`, flushed to disk, renamed into
//! place, and the directory is flushed. The rename is atomic, so a reader
//! either sees the whole blob or none of it, and a crash leaves at worst an
//! orphaned temporary file, which is never served and is removed by
//! [`FsBlobStore::remove_stale_temp_files`].

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use graftwood_core::{BlobId, RepoId};

use crate::{BlobStore, StoreError};

/// Temporary files older than this are considered abandoned by a crashed
/// writer when a store is opened.
pub const STALE_TEMP_AGE: Duration = Duration::from_secs(60 * 60);

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

/// What a [`FsBlobStore::sync_to`] did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct SyncStats {
    pub copied: u64,
    pub skipped: u64,
    pub bytes_copied: u64,
}

fn copy_new(from: &Path, to: &Path, depth: u32, stats: &mut SyncStats) -> Result<(), StoreError> {
    fs::create_dir_all(to).map_err(StoreError::backend)?;
    for entry in fs::read_dir(from).map_err(StoreError::backend)? {
        let entry = entry.map_err(StoreError::backend)?;
        let name = entry.file_name();
        let (src, dst) = (entry.path(), to.join(&name));
        let kind = entry.file_type().map_err(StoreError::backend)?;
        if kind.is_dir() {
            // `<root>/<repo>/tmp` holds writes in progress. (A repository may
            // itself be called `tmp`, which is one level up.)
            if !(depth == 1 && name == "tmp") {
                copy_new(&src, &dst, depth + 1, stats)?;
            }
        } else if kind.is_file() {
            let size = entry.metadata().map_err(StoreError::backend)?.len();
            if fs::metadata(&dst).is_ok_and(|m| m.len() == size) {
                stats.skipped += 1;
                continue;
            }
            let tmp = to.join(format!(".{}.copying", name.to_string_lossy()));
            fs::copy(&src, &tmp).map_err(StoreError::backend)?;
            File::open(&tmp)
                .and_then(|f| f.sync_all())
                .map_err(StoreError::backend)?;
            fs::rename(&tmp, &dst).map_err(StoreError::backend)?;
            stats.copied += 1;
            stats.bytes_copied += size;
        }
    }
    Ok(())
}

/// Blob storage rooted at a directory.
#[derive(Clone, Debug)]
pub struct FsBlobStore {
    root: PathBuf,
}

impl FsBlobStore {
    /// Open the store at `root`, creating the directory if needed, and remove
    /// temporary files abandoned by crashed writers.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self, StoreError> {
        let root = root.into();
        fs::create_dir_all(&root).map_err(StoreError::backend)?;
        let store = Self { root };
        store.remove_stale_temp_files(STALE_TEMP_AGE)?;
        Ok(store)
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Copy every blob file under this store's root to the same place under
    /// `dest`, skipping files `dest` already has with the same size. Blobs
    /// are immutable and named by their hash, so the same name and size is the
    /// same blob, and a repeat copy only moves what is new. Temporary files
    /// are not copied. Each file is written whole or not at all.
    pub fn sync_to(&self, dest: &Path) -> Result<SyncStats, StoreError> {
        let mut stats = SyncStats::default();
        copy_new(&self.root, dest, 0, &mut stats)?;
        Ok(stats)
    }

    /// Write one blob if it is not already there, noting the directory it went
    /// into. A file that exists with the wrong length is a torn write from a
    /// crash (the client was never told it was stored), and is replaced.
    fn write_one(
        &self,
        repo: &RepoId,
        id: &BlobId,
        frame: &[u8],
        dirs: &mut BTreeSet<PathBuf>,
    ) -> Result<(), StoreError> {
        let dest = self.blob_path(repo, id);
        if let Ok(meta) = fs::metadata(&dest)
            && meta.is_file()
            && meta.len() == frame.len() as u64
        {
            return self.touch(repo, id);
        }
        let dir = dest.parent().expect("blob paths have a parent");
        let tmp_dir = self.tmp_dir(repo);
        for needed in [dir, tmp_dir.as_path()] {
            fs::create_dir_all(needed)
                .map_err(|err| StoreError::backend(context("create directory", needed, err)))?;
        }
        let tmp = self.temp_path(repo);
        if let Err(err) = write_synced(&tmp, &dest, frame) {
            // Do not leave a half-written file behind.
            let _ = fs::remove_file(&tmp);
            return Err(StoreError::backend(err));
        }
        dirs.insert(dir.to_owned());
        Ok(())
    }

    fn repo_dir(&self, repo: &RepoId) -> PathBuf {
        self.root.join(repo.as_str())
    }

    fn tmp_dir(&self, repo: &RepoId) -> PathBuf {
        self.repo_dir(repo).join("tmp")
    }

    /// Where the frame for `id` lives (it may not exist).
    pub fn blob_path(&self, repo: &RepoId, id: &BlobId) -> PathBuf {
        let hex = id.to_hex();
        self.repo_dir(repo)
            .join("blobs")
            .join(&hex[..2])
            .join(&hex[2..])
    }

    fn temp_path(&self, repo: &RepoId) -> PathBuf {
        let n = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .map(|d| d.subsec_nanos())
            .unwrap_or(0);
        self.tmp_dir(repo)
            .join(format!("{}-{n}-{nanos}.tmp", std::process::id()))
    }

    /// Delete temporary files not modified for at least `older_than`, in every
    /// repository, and return how many were removed. Recent files are left
    /// alone because another process may be writing them.
    pub fn remove_stale_temp_files(&self, older_than: Duration) -> Result<usize, StoreError> {
        let mut removed = 0;
        let repos = match fs::read_dir(&self.root) {
            Ok(entries) => entries,
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(0),
            Err(err) => return Err(StoreError::backend(err)),
        };
        for repo in repos {
            let tmp = repo.map_err(StoreError::backend)?.path().join("tmp");
            let files = match fs::read_dir(&tmp) {
                Ok(files) => files,
                // No temporary directory, or the entry is not a repository
                // directory at all (a stray file in the root).
                Err(err)
                    if matches!(
                        err.kind(),
                        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
                    ) =>
                {
                    continue;
                }
                Err(err) => return Err(StoreError::backend(err)),
            };
            for file in files {
                // A writer renames its temporary file into place the moment it
                // finishes, which can be between our listing the directory and
                // looking at the entry. A file that is gone is not a problem,
                // it means that write completed.
                let file = match file {
                    Ok(file) => file,
                    Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                    Err(err) => return Err(StoreError::backend(err)),
                };
                let meta = match file.metadata() {
                    Ok(meta) => meta,
                    Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                    Err(err) => return Err(StoreError::backend(err)),
                };
                if !meta.is_file() {
                    continue;
                }
                // A file being written right now can carry a modification time
                // slightly ahead of our clock, because clocks and file
                // timestamps are not perfectly in step, and some filesystems
                // cannot report a time at all. Neither can be shown to be
                // stale, and deleting a live writer's file would corrupt its
                // write, so treat both as brand new.
                let age = match meta.modified() {
                    Ok(modified) => SystemTime::now()
                        .duration_since(modified)
                        .unwrap_or(Duration::ZERO),
                    Err(_) => Duration::ZERO,
                };
                if age >= older_than {
                    match fs::remove_file(file.path()) {
                        Ok(()) => removed += 1,
                        // Another process got there first.
                        Err(err) if err.kind() == io::ErrorKind::NotFound => {}
                        Err(err) => return Err(StoreError::backend(err)),
                    }
                }
            }
        }
        Ok(removed)
    }
}

/// An I/O failure that says what was being done and to which path.
fn context(operation: &str, path: &Path, err: io::Error) -> io::Error {
    io::Error::new(err.kind(), format!("{operation} {}: {err}", path.display()))
}

/// Push a file's data to the drive. On macOS this is a plain `fsync`, which
/// does not flush the drive's own cache (std's `sync_all` does, at about
/// 3.6 ms a call, which made a durable import of 10,000 files take a minute);
/// a batch ends with [`flush_drive`], which does. Elsewhere `fsync` is the
/// whole story, so this is `fdatasync`.
fn sync_light(file: &File) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        rustix::fs::fsync(file).map_err(io::Error::from)
    }
    #[cfg(not(target_os = "macos"))]
    {
        file.sync_data()
    }
}

/// Flush the drive's cache, so everything pushed with [`sync_light`] before
/// this is durable. Needed only where `fsync` does not do it (macOS).
fn flush_drive(file: &File) -> io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        rustix::fs::fcntl_fullfsync(file).map_err(io::Error::from)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = file;
        Ok(())
    }
}

/// Write a blob to `dest` under another name and rename it into place, with
/// its data pushed to the drive first. The directory entry and the drive's
/// cache are the caller's to settle, once for a whole batch.
fn write_synced(tmp: &Path, dest: &Path, frame: &[u8]) -> io::Result<()> {
    {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(tmp)
            .map_err(|err| context("create", tmp, err))?;
        file.write_all(frame)
            .map_err(|err| context("write", tmp, err))?;
        sync_light(&file).map_err(|err| context("sync", tmp, err))?;
    }
    fs::rename(tmp, dest).map_err(|err| context("rename to", dest, err))
}

/// Make the renames into `dirs` durable, and flush the drive once.
fn settle(dirs: &BTreeSet<PathBuf>) -> io::Result<()> {
    let mut last = None;
    for dir in dirs {
        let handle = File::open(dir).map_err(|err| context("open directory", dir, err))?;
        sync_light(&handle).map_err(|err| context("sync directory", dir, err))?;
        last = Some(handle);
    }
    match last {
        Some(handle) => flush_drive(&handle),
        None => Ok(()),
    }
}

impl BlobStore for FsBlobStore {
    fn put_frame(&self, repo: &RepoId, id: &BlobId, frame: &[u8]) -> Result<(), StoreError> {
        let mut dirs = BTreeSet::new();
        self.write_one(repo, id, frame, &mut dirs)?;
        settle(&dirs).map_err(StoreError::backend)
    }

    /// Store many blobs and make them all durable together: each file's data
    /// is pushed to the drive as it is written, and the directory entries and
    /// the drive's cache are settled once at the end, so the cost of a sync is
    /// shared by the whole batch. Nothing is acknowledged before that.
    fn put_frames(&self, repo: &RepoId, frames: &[(BlobId, Vec<u8>)]) -> Result<(), StoreError> {
        // Files are independent, so several at once keep the drive busy where
        // each `fsync` is a real flush.
        const PARALLEL_FROM: usize = 16;
        let threads = if frames.len() >= PARALLEL_FROM {
            std::thread::available_parallelism()
                .map_or(1, usize::from)
                .min(8)
        } else {
            1
        };
        let chunk = frames.len().div_ceil(threads).max(1);
        let results: Vec<Result<BTreeSet<PathBuf>, StoreError>> = std::thread::scope(|scope| {
            let handles: Vec<_> = frames
                .chunks(chunk)
                .map(|part| {
                    scope.spawn(move || {
                        let mut dirs = BTreeSet::new();
                        for (id, frame) in part {
                            self.write_one(repo, id, frame, &mut dirs)?;
                        }
                        Ok(dirs)
                    })
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().expect("a writer panicked"))
                .collect()
        });
        let mut dirs = BTreeSet::new();
        for result in results {
            dirs.extend(result?);
        }
        settle(&dirs).map_err(StoreError::backend)
    }

    fn get_frame(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Vec<u8>>, StoreError> {
        match fs::read(self.blob_path(repo, id)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(err) => Err(StoreError::backend(err)),
        }
    }

    fn contains(&self, repo: &RepoId, id: &BlobId) -> Result<bool, StoreError> {
        match fs::metadata(self.blob_path(repo, id)) {
            Ok(meta) => Ok(meta.is_file()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(StoreError::backend(err)),
        }
    }

    fn can_sweep(&self) -> bool {
        true
    }

    fn touch(&self, repo: &RepoId, id: &BlobId) -> Result<(), StoreError> {
        match fs::File::options()
            .write(true)
            .open(self.blob_path(repo, id))
            .and_then(|f| f.set_modified(SystemTime::now()))
        {
            Ok(()) => Ok(()),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(()),
            Err(err) => Err(StoreError::backend(err)),
        }
    }

    fn list_blobs(
        &self,
        repo: &RepoId,
        after: Option<&BlobId>,
        limit: usize,
    ) -> Result<Vec<crate::BlobEntry>, StoreError> {
        let root = self.repo_dir(repo).join("blobs");
        let after_hex = after.map(BlobId::to_hex);
        let mut prefixes: Vec<String> = match fs::read_dir(&root) {
            Ok(dir) => dir
                .filter_map(Result::ok)
                .filter_map(|e| e.file_name().into_string().ok())
                .filter(|n| n.len() == 2)
                .collect(),
            Err(err) if err.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(StoreError::backend(err)),
        };
        prefixes.sort();
        let mut out = Vec::new();
        for prefix in prefixes {
            if after_hex
                .as_ref()
                .is_some_and(|a| prefix.as_str() < &a[..2])
            {
                continue;
            }
            let mut names: Vec<String> = fs::read_dir(root.join(&prefix))
                .map_err(StoreError::backend)?
                .filter_map(Result::ok)
                .filter_map(|e| e.file_name().into_string().ok())
                .collect();
            names.sort();
            for name in names {
                let hex = format!("{prefix}{name}");
                if after_hex.as_ref().is_some_and(|a| hex <= *a) {
                    continue;
                }
                let Ok(id) = hex.parse::<BlobId>() else {
                    continue; // Not a blob: leave it alone.
                };
                let meta = match fs::metadata(root.join(&prefix).join(&name)) {
                    Ok(m) if m.is_file() => m,
                    _ => continue,
                };
                let stored_at = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_secs());
                out.push(crate::BlobEntry {
                    id,
                    stored_at,
                    size: meta.len(),
                });
                if out.len() >= limit {
                    return Ok(out);
                }
            }
        }
        Ok(out)
    }

    fn delete_blob(&self, repo: &RepoId, id: &BlobId) -> Result<bool, StoreError> {
        match fs::remove_file(self.blob_path(repo, id)) {
            Ok(()) => Ok(true),
            Err(err) if err.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(StoreError::backend(err)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conformance;
    use graftwood_core::Blob;
    use tempfile::TempDir;

    /// A store that deletes its directory when dropped.
    struct Temp {
        store: FsBlobStore,
        _dir: TempDir,
    }

    impl Temp {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let store = FsBlobStore::open(dir.path()).unwrap();
            Self { store, _dir: dir }
        }
    }

    impl BlobStore for Temp {
        fn put_frame(&self, repo: &RepoId, id: &BlobId, frame: &[u8]) -> Result<(), StoreError> {
            self.store.put_frame(repo, id, frame)
        }

        fn put_frames(
            &self,
            repo: &RepoId,
            frames: &[(BlobId, Vec<u8>)],
        ) -> Result<(), StoreError> {
            self.store.put_frames(repo, frames)
        }

        fn get_frame(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Vec<u8>>, StoreError> {
            self.store.get_frame(repo, id)
        }

        fn contains(&self, repo: &RepoId, id: &BlobId) -> Result<bool, StoreError> {
            self.store.contains(repo, id)
        }

        fn can_sweep(&self) -> bool {
            self.store.can_sweep()
        }

        fn touch(&self, repo: &RepoId, id: &BlobId) -> Result<(), StoreError> {
            self.store.touch(repo, id)
        }

        fn list_blobs(
            &self,
            repo: &RepoId,
            after: Option<&BlobId>,
            limit: usize,
        ) -> Result<Vec<crate::BlobEntry>, StoreError> {
            self.store.list_blobs(repo, after, limit)
        }

        fn delete_blob(&self, repo: &RepoId, id: &BlobId) -> Result<bool, StoreError> {
            self.store.delete_blob(repo, id)
        }
    }

    fn repo() -> RepoId {
        RepoId::new("fs-test").unwrap()
    }

    fn blob(content: &[u8]) -> Blob {
        Blob::new(content.to_vec()).unwrap()
    }

    #[test]
    fn blob_store_conforms() {
        conformance::blob_store(Temp::new);
    }

    #[test]
    fn a_torn_file_left_by_a_crash_is_replaced_not_trusted() {
        // A crash can leave a renamed file whose data never reached the drive.
        // The client was never told it was stored, so it uploads again, and
        // that must repair it rather than see a file there and skip.
        let t = Temp::new();
        let b = blob(b"a blob that was being written when the power went");
        let id = b.id();
        let frame = graftwood_core::frame::encode(b.content()).unwrap();
        let dest = t.store.blob_path(&repo(), &id);
        fs::create_dir_all(dest.parent().unwrap()).unwrap();
        fs::write(&dest, &frame[..frame.len() / 2]).unwrap();
        t.store.put_frames(&repo(), &[(id, frame.clone())]).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), frame);
        assert_eq!(
            t.store.get(&repo(), &id).unwrap().unwrap().content(),
            b.content()
        );
        // And an intact one is left alone.
        let before = fs::metadata(&dest).unwrap().modified().unwrap();
        t.store.put_frames(&repo(), &[(id, frame)]).unwrap();
        assert!(fs::metadata(&dest).unwrap().modified().unwrap() >= before);
        assert_eq!(t.store.list_blobs(&repo(), None, 10).unwrap().len(), 1);
    }

    #[test]
    fn a_batch_leaves_no_temporary_files_and_a_big_one_runs_in_parallel() {
        let t = Temp::new();
        let frames: Vec<(BlobId, Vec<u8>)> = (0..200)
            .map(|i| {
                let b = blob(format!("batch blob {i}").as_bytes());
                (b.id(), graftwood_core::frame::encode(b.content()).unwrap())
            })
            .collect();
        t.store.put_frames(&repo(), &frames).unwrap();
        assert_eq!(t.store.list_blobs(&repo(), None, 1000).unwrap().len(), 200);
        for (id, _) in &frames {
            assert!(t.store.get(&repo(), id).unwrap().is_some());
        }
        let leftovers = fs::read_dir(t.store.tmp_dir(&repo())).unwrap().count();
        assert_eq!(leftovers, 0, "nothing is left in tmp");
    }

    #[test]
    fn blob_sweep_conforms() {
        conformance::blob_sweep(Temp::new);
    }

    #[test]
    fn storing_an_existing_blob_renews_its_time() {
        let t = Temp::new();
        let id = t.store.put(&repo(), &blob(b"renew")).unwrap();
        let path = t.store.blob_path(&repo(), &id);
        let old = SystemTime::now() - std::time::Duration::from_secs(10 * 86_400);
        fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(old)
            .unwrap();
        let listed = t.store.list_blobs(&repo(), None, 10).unwrap();
        assert!(listed[0].stored_at + 86_400 < crate::unix_now());
        t.store.put(&repo(), &blob(b"renew")).unwrap();
        let listed = t.store.list_blobs(&repo(), None, 10).unwrap();
        assert!(listed[0].stored_at + 60 > crate::unix_now(), "renewed");
    }

    #[test]
    fn files_are_laid_out_by_id() {
        let t = Temp::new();
        let b = blob(b"layout");
        let id = t.store.put(&repo(), &b).unwrap();
        let hex = id.to_hex();
        let expected = t
            .store
            .root()
            .join("fs-test")
            .join("blobs")
            .join(&hex[..2])
            .join(&hex[2..]);
        assert_eq!(t.store.blob_path(&repo(), &id), expected);
        assert!(expected.is_file());
    }

    #[test]
    fn data_survives_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let big = blob(&b"persist me. ".repeat(5000));
        let id = {
            let store = FsBlobStore::open(dir.path()).unwrap();
            store.put(&repo(), &big).unwrap()
        };
        let reopened = FsBlobStore::open(dir.path()).unwrap();
        assert_eq!(
            reopened.get(&repo(), &id).unwrap().unwrap().content(),
            big.content()
        );
    }

    #[test]
    fn no_temporary_files_remain_after_writes() {
        let t = Temp::new();
        for i in 0..20 {
            t.store
                .put(&repo(), &blob(format!("blob {i}").as_bytes()))
                .unwrap();
        }
        let tmp = t.store.root().join("fs-test").join("tmp");
        assert_eq!(fs::read_dir(tmp).unwrap().count(), 0);
    }

    #[test]
    fn stray_temporary_files_are_never_served() {
        let t = Temp::new();
        let b = blob(b"half written");
        let id = b.id();
        let tmp = t.store.root().join("fs-test").join("tmp");
        fs::create_dir_all(&tmp).unwrap();
        // A crashed writer left bytes behind under a temporary name.
        fs::write(tmp.join("999-0-0.tmp"), b"partial garbage").unwrap();

        assert!(!t.store.contains(&repo(), &id).unwrap());
        assert!(t.store.get(&repo(), &id).unwrap().is_none());
        // And a real write still works alongside it.
        t.store.put(&repo(), &b).unwrap();
        assert_eq!(
            t.store.get(&repo(), &id).unwrap().unwrap().content(),
            b"half written"
        );
    }

    #[test]
    fn stale_temporary_files_are_removed_but_fresh_ones_are_not() {
        let t = Temp::new();
        let tmp = t.store.root().join("fs-test").join("tmp");
        fs::create_dir_all(&tmp).unwrap();
        fs::write(tmp.join("a.tmp"), b"x").unwrap();
        fs::write(tmp.join("b.tmp"), b"y").unwrap();

        // Just created, so well under an hour old.
        assert_eq!(t.store.remove_stale_temp_files(STALE_TEMP_AGE).unwrap(), 0);
        assert_eq!(fs::read_dir(&tmp).unwrap().count(), 2);

        assert_eq!(t.store.remove_stale_temp_files(Duration::ZERO).unwrap(), 2);
        assert_eq!(fs::read_dir(&tmp).unwrap().count(), 0);
        // Nothing to do the second time, and no repositories is fine.
        assert_eq!(t.store.remove_stale_temp_files(Duration::ZERO).unwrap(), 0);
        let empty = Temp::new();
        assert_eq!(
            empty.store.remove_stale_temp_files(Duration::ZERO).unwrap(),
            0
        );
    }

    fn set_age(path: &Path, age: Duration) {
        let file = OpenOptions::new().write(true).open(path).unwrap();
        file.set_modified(SystemTime::now() - age).unwrap();
    }

    #[test]
    fn only_genuinely_old_temporary_files_are_stale() {
        let t = Temp::new();
        let tmp = t.store.root().join("fs-test").join("tmp");
        fs::create_dir_all(&tmp).unwrap();
        for name in ["old.tmp", "recent.tmp", "future.tmp"] {
            fs::write(tmp.join(name), b"x").unwrap();
        }
        set_age(&tmp.join("old.tmp"), STALE_TEMP_AGE * 2);
        set_age(&tmp.join("recent.tmp"), Duration::from_secs(60));
        // A live writer's file can look like it comes from the future, since
        // file timestamps and our clock are not perfectly in step. It must
        // never be swept, or the writer's rename would fail.
        let future = OpenOptions::new()
            .write(true)
            .open(tmp.join("future.tmp"))
            .unwrap();
        future
            .set_modified(SystemTime::now() + Duration::from_secs(3600))
            .unwrap();

        assert_eq!(t.store.remove_stale_temp_files(STALE_TEMP_AGE).unwrap(), 1);
        assert!(!tmp.join("old.tmp").exists());
        assert!(tmp.join("recent.tmp").exists());
        assert!(tmp.join("future.tmp").exists());
    }

    #[test]
    fn corruption_on_disk_is_reported_not_returned() {
        let t = Temp::new();
        let b = blob(&b"precious data ".repeat(100));
        let id = t.store.put(&repo(), &b).unwrap();
        let path = t.store.blob_path(&repo(), &id);

        let original = fs::read(&path).unwrap();
        // Flip every byte in turn: no corrupted frame may yield a blob.
        for i in 0..original.len() {
            let mut bad = original.clone();
            bad[i] ^= 0x40;
            fs::write(&path, &bad).unwrap();
            assert!(
                t.store.get(&repo(), &id).is_err(),
                "flip at byte {i} was returned as a blob"
            );
        }

        // Truncation and an empty file are caught too.
        fs::write(&path, &original[..original.len() / 2]).unwrap();
        assert!(t.store.get(&repo(), &id).is_err());
        fs::write(&path, b"").unwrap();
        assert!(t.store.get(&repo(), &id).is_err());

        // The raw frame is still readable for diagnosis.
        assert_eq!(t.store.get_frame(&repo(), &id).unwrap().unwrap(), b"");
    }

    /// Opening a store sweeps stale temporary files while other processes are
    /// writing, and a writer finishing renames its temporary file away at any
    /// moment, including between the sweep listing a directory and looking at
    /// one of its entries. That must never make the sweep, or `open`, fail.
    #[test]
    fn sweeping_while_writers_finish_never_fails() {
        use std::sync::Arc;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::thread;

        let dir = tempfile::tempdir().unwrap();
        let store = Arc::new(FsBlobStore::open(dir.path()).unwrap());
        let done = Arc::new(AtomicBool::new(false));

        let writers: Vec<_> = (0..4)
            .map(|w| {
                let store = Arc::clone(&store);
                thread::spawn(move || {
                    for i in 0..400 {
                        let b = blob(format!("writer {w} blob {i}").as_bytes());
                        store.put(&repo(), &b).unwrap();
                    }
                })
            })
            .collect();
        let sweepers: Vec<_> = (0..2)
            .map(|_| {
                let (dir, done) = (dir.path().to_owned(), Arc::clone(&done));
                thread::spawn(move || {
                    let mut sweeps = 0u32;
                    while !done.load(Ordering::Relaxed) {
                        // Exactly what `open` does, repeatedly.
                        FsBlobStore::open(&dir).unwrap();
                        sweeps += 1;
                    }
                    sweeps
                })
            })
            .collect();
        for writer in writers {
            writer.join().unwrap();
        }
        done.store(true, Ordering::Relaxed);
        let sweeps: u32 = sweepers.into_iter().map(|s| s.join().unwrap()).sum();
        assert!(sweeps > 0);
    }

    #[test]
    fn a_stray_file_in_the_root_does_not_break_opening() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("not-a-repository"), b"left by someone").unwrap();
        let store = FsBlobStore::open(dir.path()).unwrap();
        assert_eq!(store.remove_stale_temp_files(Duration::ZERO).unwrap(), 0);
        store.put(&repo(), &blob(b"still works")).unwrap();
    }

    #[test]
    fn opening_on_a_file_fails() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-dir");
        fs::write(&file, b"x").unwrap();
        assert!(FsBlobStore::open(&file).is_err());
    }

    #[test]
    fn repositories_get_their_own_directories() {
        let t = Temp::new();
        let a = RepoId::new("a").unwrap();
        t.store.put(&a, &blob(b"x")).unwrap();
        assert!(t.store.root().join("a").is_dir());
        assert!(!t.store.root().join("b").exists());
    }
}
