//! `gw mount`: a read-only virtual checkout served over NFS (task 5.12,
//! ADR 0041).
//!
//! The operating system mounts a loopback NFS server, and every read becomes a
//! request for just the tree or file needed, through the same verified cache
//! as everything else. NFS is used because it needs no kernel extension and
//! works the same on macOS and Linux. Mounting itself needs the privileges
//! `mount` always needs, so `gw` serves and prints the command to run.

use std::sync::Mutex;

use async_trait::async_trait;
use graftwood_client::virtualfs::{Attr, Inode, Kind, ROOT, VirtualTree};
use graftwood_client::{Client, ClientError};
use nfsserve::nfs::{
    fattr3, fileid3, filename3, ftype3, nfspath3, nfsstat3, nfstime3, sattr3, specdata3,
};
use nfsserve::vfs::{DirEntry, NFSFileSystem, ReadDirResult, VFSCapabilities};

/// What the mount reads objects through.
pub type Reader = graftwood_client::tiers::Fallback<Client>;

pub struct View {
    tree: Mutex<VirtualTree<Reader>>,
}

impl View {
    pub fn new(tree: VirtualTree<Reader>) -> Self {
        Self {
            tree: Mutex::new(tree),
        }
    }

    /// Run blocking work on the tree without stalling the server's other tasks.
    fn with<T>(
        &self,
        work: impl FnOnce(&mut VirtualTree<Reader>) -> Result<T, ClientError>,
    ) -> Result<T, nfsstat3> {
        tokio::task::block_in_place(|| {
            let mut tree = self.tree.lock().map_err(|_| nfsstat3::NFS3ERR_IO)?;
            work(&mut tree).map_err(status)
        })
    }
}

fn status(err: ClientError) -> nfsstat3 {
    match err {
        ClientError::NotFound(_) => nfsstat3::NFS3ERR_NOENT,
        ClientError::Protocol(m) if m.starts_with("not a directory") => nfsstat3::NFS3ERR_NOTDIR,
        ClientError::Protocol(m) if m.starts_with("not a") => nfsstat3::NFS3ERR_INVAL,
        _ => nfsstat3::NFS3ERR_IO,
    }
}

fn attributes(id: Inode, attr: Attr) -> fattr3 {
    let (ftype, mode, nlink) = match attr.kind {
        Kind::Directory => (ftype3::NF3DIR, 0o555, 2),
        Kind::File { executable: true } => (ftype3::NF3REG, 0o555, 1),
        Kind::File { executable: false } => (ftype3::NF3REG, 0o444, 1),
        Kind::Symlink => (ftype3::NF3LNK, 0o777, 1),
    };
    let time = nfstime3 {
        seconds: u32::try_from(attr.mtime_secs.max(0)).unwrap_or(u32::MAX),
        nseconds: 0,
    };
    fattr3 {
        ftype,
        mode,
        nlink,
        uid: 0,
        gid: 0,
        size: attr.size,
        used: attr.size,
        rdev: specdata3::default(),
        fsid: 0,
        fileid: id,
        atime: time,
        mtime: time,
        ctime: time,
    }
}

#[async_trait]
impl NFSFileSystem for View {
    fn capabilities(&self) -> VFSCapabilities {
        VFSCapabilities::ReadOnly
    }

    fn root_dir(&self) -> fileid3 {
        ROOT
    }

    async fn lookup(&self, dirid: fileid3, filename: &filename3) -> Result<fileid3, nfsstat3> {
        let name = std::str::from_utf8(&filename.0).map_err(|_| nfsstat3::NFS3ERR_NOENT)?;
        self.with(|t| match name {
            "." => t.attr(dirid).map(|_| dirid),
            ".." => t.parent(dirid),
            name => t
                .lookup(dirid, name)?
                .ok_or_else(|| ClientError::NotFound(name.to_owned())),
        })
    }

    async fn getattr(&self, id: fileid3) -> Result<fattr3, nfsstat3> {
        self.with(|t| t.attr(id).map(|a| attributes(id, a)))
    }

    async fn setattr(&self, _: fileid3, _: sattr3) -> Result<fattr3, nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn read(
        &self,
        id: fileid3,
        offset: u64,
        count: u32,
    ) -> Result<(Vec<u8>, bool), nfsstat3> {
        self.with(|t| t.read(id, offset, count))
    }

    async fn write(&self, _: fileid3, _: u64, _: &[u8]) -> Result<fattr3, nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn create(
        &self,
        _: fileid3,
        _: &filename3,
        _: sattr3,
    ) -> Result<(fileid3, fattr3), nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn create_exclusive(&self, _: fileid3, _: &filename3) -> Result<fileid3, nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn mkdir(&self, _: fileid3, _: &filename3) -> Result<(fileid3, fattr3), nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn remove(&self, _: fileid3, _: &filename3) -> Result<(), nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn rename(
        &self,
        _: fileid3,
        _: &filename3,
        _: fileid3,
        _: &filename3,
    ) -> Result<(), nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn readdir(
        &self,
        dirid: fileid3,
        start_after: fileid3,
        max_entries: usize,
    ) -> Result<ReadDirResult, nfsstat3> {
        self.with(|t| {
            // Inodes of a directory's entries rise with their names, so a
            // listing resumes after any inode it has already returned.
            let all = t.readdir(dirid)?;
            let rest: Vec<(String, Inode)> = all
                .into_iter()
                .filter(|(_, id)| *id > start_after)
                .collect();
            let end = rest.len() <= max_entries;
            let mut entries = Vec::new();
            for (name, id) in rest.into_iter().take(max_entries) {
                let attr = attributes(id, t.attr(id)?);
                entries.push(DirEntry {
                    fileid: id,
                    name: name.into_bytes().into(),
                    attr,
                });
            }
            Ok(ReadDirResult { entries, end })
        })
    }

    async fn symlink(
        &self,
        _: fileid3,
        _: &filename3,
        _: &nfspath3,
        _: &sattr3,
    ) -> Result<(fileid3, fattr3), nfsstat3> {
        Err(nfsstat3::NFS3ERR_ROFS)
    }

    async fn readlink(&self, id: fileid3) -> Result<nfspath3, nfsstat3> {
        self.with(|t| t.readlink(id).map(Into::into))
    }
}
