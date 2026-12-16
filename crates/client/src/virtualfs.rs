//! A virtual, read-only view of a changeset (task 5.12, ADR 0041).
//!
//! Nothing is downloaded when the view is made. A directory's tree is fetched
//! the first time it is listed, and a file's blob the first time its size or
//! content is asked for, then kept in the cache like everything else. So a
//! repository of any size can be browsed at once and only what is touched
//! costs anything.
//!
//! This is the platform-independent core. A file system front end (the NFS
//! server in `gw mount`) turns operating-system calls into these operations.
//! It is read-only: edits are made in an ordinary working copy.

use std::collections::BTreeMap;
use std::sync::Arc;

use graftwood_core::{BlobId, ChangesetId, FileMode, RepoId, TreeEntry, TreeId};

use crate::ClientError;
use crate::cache::DiskCache;
use crate::fetch::{ObjectSource, Remote};

type Result<T> = std::result::Result<T, ClientError>;

/// An inode number. The root is always [`ROOT`]. A node keeps its number for
/// the life of the view.
pub type Inode = u64;

pub const ROOT: Inode = 1;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Directory,
    File { executable: bool },
    Symlink,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Attr {
    pub kind: Kind,
    pub size: u64,
    pub mtime_secs: i64,
}

enum Node {
    Dir {
        tree: TreeId,
        children: Option<BTreeMap<String, Inode>>,
    },
    File {
        blob: BlobId,
        mode: FileMode,
        size: Option<u64>,
    },
}

pub struct VirtualTree<S> {
    source: S,
    cache: Arc<DiskCache>,
    repo: RepoId,
    nodes: Vec<Node>,
    /// The directory each node is in. The root is its own parent.
    parents: Vec<Inode>,
    mtime_secs: i64,
    /// The blob read last, so reading a large file in pieces does not open it
    /// again for every piece.
    last: Option<(BlobId, Arc<Vec<u8>>)>,
}

impl<S: ObjectSource> VirtualTree<S> {
    /// A view of `changeset`. Only its root tree is looked up now.
    pub fn open(
        mut source: S,
        cache: Arc<DiskCache>,
        repo: RepoId,
        changeset: &ChangesetId,
        mtime_secs: i64,
    ) -> Result<Self> {
        let root = Remote::new(&mut source, &cache, repo.clone()).root_tree(changeset)?;
        Ok(Self {
            source,
            cache,
            repo,
            nodes: vec![Node::Dir {
                tree: root,
                children: None,
            }],
            parents: vec![ROOT],
            mtime_secs,
            last: None,
        })
    }

    fn node(&self, id: Inode) -> Result<&Node> {
        id.checked_sub(1)
            .and_then(|i| self.nodes.get(usize::try_from(i).ok()?))
            .ok_or_else(|| ClientError::NotFound(format!("no node {id}")))
    }

    /// The entries of a directory, fetching its tree if it has not been seen.
    fn load(&mut self, dir: Inode) -> Result<()> {
        let tree_id = match self.node(dir)? {
            Node::Dir {
                children: Some(_), ..
            } => return Ok(()),
            Node::Dir { tree, .. } => *tree,
            Node::File { .. } => return Err(ClientError::Protocol("not a directory".into())),
        };
        let tree = Remote::new(&mut self.source, &self.cache, self.repo.clone()).tree(&tree_id)?;
        let mut children = BTreeMap::new();
        for (name, entry) in tree.iter() {
            let node = match entry {
                TreeEntry::Dir(t) => Node::Dir {
                    tree: *t,
                    children: None,
                },
                TreeEntry::File { blob, mode } => Node::File {
                    blob: *blob,
                    mode: *mode,
                    size: None,
                },
            };
            self.nodes.push(node);
            self.parents.push(dir);
            children.insert(name.as_str().to_owned(), self.nodes.len() as Inode);
        }
        let index = usize::try_from(dir - 1).expect("an index");
        if let Node::Dir { children: slot, .. } = &mut self.nodes[index] {
            *slot = Some(children);
        }
        Ok(())
    }

    /// The directory a node is in (the root's parent is the root).
    pub fn parent(&self, id: Inode) -> Result<Inode> {
        self.node(id)?;
        Ok(self.parents[usize::try_from(id - 1).expect("an index")])
    }

    /// The names in a directory, in order, with their inodes. Listing does
    /// not fetch any file.
    pub fn readdir(&mut self, dir: Inode) -> Result<Vec<(String, Inode)>> {
        self.load(dir)?;
        match self.node(dir)? {
            Node::Dir {
                children: Some(c), ..
            } => Ok(c.iter().map(|(n, i)| (n.clone(), *i)).collect()),
            _ => unreachable!("loaded above"),
        }
    }

    pub fn lookup(&mut self, dir: Inode, name: &str) -> Result<Option<Inode>> {
        self.load(dir)?;
        match self.node(dir)? {
            Node::Dir {
                children: Some(c), ..
            } => Ok(c.get(name).copied()),
            _ => unreachable!("loaded above"),
        }
    }

    fn content(&mut self, blob: &BlobId) -> Result<Arc<Vec<u8>>> {
        if let Some((id, content)) = &self.last
            && id == blob
        {
            return Ok(Arc::clone(content));
        }
        let content = Arc::new(
            Remote::new(&mut self.source, &self.cache, self.repo.clone())
                .blob(blob)?
                .into_content(),
        );
        self.last = Some((*blob, Arc::clone(&content)));
        Ok(content)
    }

    /// What a node is. A file's size is not in the tree, so asking for it
    /// fetches the file (once; it is then cached).
    pub fn attr(&mut self, id: Inode) -> Result<Attr> {
        let mtime_secs = self.mtime_secs;
        let (blob, mode, known) = match self.node(id)? {
            Node::Dir { .. } => {
                return Ok(Attr {
                    kind: Kind::Directory,
                    size: 0,
                    mtime_secs,
                });
            }
            Node::File { blob, mode, size } => (*blob, *mode, *size),
        };
        let size = match known {
            Some(s) => s,
            None => {
                let size = self.content(&blob)?.len() as u64;
                let index = usize::try_from(id - 1).expect("an index");
                if let Node::File { size: slot, .. } = &mut self.nodes[index] {
                    *slot = Some(size);
                }
                size
            }
        };
        let kind = match mode {
            FileMode::Symlink => Kind::Symlink,
            FileMode::Executable => Kind::File { executable: true },
            FileMode::Regular => Kind::File { executable: false },
        };
        Ok(Attr {
            kind,
            size,
            mtime_secs,
        })
    }

    /// Up to `count` bytes of a file from `offset`, and whether that reaches
    /// its end.
    pub fn read(&mut self, id: Inode, offset: u64, count: u32) -> Result<(Vec<u8>, bool)> {
        let blob = match self.node(id)? {
            Node::File { blob, mode, .. } if *mode != FileMode::Symlink => *blob,
            _ => return Err(ClientError::Protocol("not a regular file".into())),
        };
        let content = self.content(&blob)?;
        let start = usize::try_from(offset)
            .unwrap_or(usize::MAX)
            .min(content.len());
        let end = start.saturating_add(count as usize).min(content.len());
        Ok((content[start..end].to_vec(), end == content.len()))
    }

    /// Where a symbolic link points.
    pub fn readlink(&mut self, id: Inode) -> Result<Vec<u8>> {
        let blob = match self.node(id)? {
            Node::File {
                blob,
                mode: FileMode::Symlink,
                ..
            } => *blob,
            _ => return Err(ClientError::Protocol("not a symbolic link".into())),
        };
        Ok(self.content(&blob)?.as_ref().clone())
    }

    /// How many nodes have been seen so far: a measure of how much of the
    /// tree has been touched.
    pub fn nodes_seen(&self) -> usize {
        self.nodes.len()
    }
}

#[cfg(test)]
mod tests {
    use graftwood_core::RepoId;

    use super::*;
    use crate::fetch::tests::Mock;

    fn setup(mock: &mut Mock) -> ChangesetId {
        mock.add_entries(
            1,
            &[
                ("README.md", "readme\n", FileMode::Regular),
                ("bin/run.sh", "#!/bin/sh\n", FileMode::Executable),
                ("link", "README.md", FileMode::Symlink),
                ("src/lib.rs", "0123456789", FileMode::Regular),
                ("src/util/mod.rs", "util\n", FileMode::Regular),
                ("docs/guide.md", "guide\n", FileMode::Regular),
            ],
        )
    }

    fn open(mock: Mock, cs: &ChangesetId) -> (VirtualTree<Mock>, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(DiskCache::open(dir.path(), 1 << 22).unwrap());
        (
            VirtualTree::open(mock, cache, RepoId::new("v").unwrap(), cs, 1_700_000_000).unwrap(),
            dir,
        )
    }

    #[test]
    fn nothing_is_fetched_until_something_is_looked_at() {
        let mut mock = Mock::default();
        let cs = setup(&mut mock);
        let (mut tree, _dir) = open(mock, &cs);
        assert_eq!(tree.source.requests(), 1, "just the root lookup");
        assert_eq!(tree.nodes_seen(), 1);

        let top = tree.readdir(ROOT).unwrap();
        assert_eq!(
            top.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            ["README.md", "bin", "docs", "link", "src"]
        );
        assert_eq!(
            tree.source.requests(),
            2,
            "one tree; no files and no subdirectories"
        );
        // Listing again costs nothing.
        tree.readdir(ROOT).unwrap();
        assert_eq!(tree.source.requests(), 2);
    }

    #[test]
    fn walking_down_fetches_only_what_is_on_the_way() {
        let mut mock = Mock::default();
        let cs = setup(&mut mock);
        let (mut tree, _dir) = open(mock, &cs);
        let src = tree.lookup(ROOT, "src").unwrap().unwrap();
        let util = tree.lookup(src, "util").unwrap().unwrap();
        let module = tree.lookup(util, "mod.rs").unwrap().unwrap();
        assert_eq!(tree.lookup(ROOT, "nope").unwrap(), None);
        assert_eq!(tree.lookup(src, "missing").unwrap(), None);
        // The root, src and src/util trees, and the root lookup. No docs, bin or files.
        assert_eq!(tree.source.requests(), 4);
        assert_eq!(tree.attr(module).unwrap().size, 5);
        assert_eq!(
            tree.source.requests(),
            5,
            "the file only when its size was wanted"
        );
        assert_eq!(tree.attr(module).unwrap().size, 5);
        assert_eq!(tree.source.requests(), 5, "and only once");
    }

    #[test]
    fn attributes_say_what_things_are() {
        let mut mock = Mock::default();
        let cs = setup(&mut mock);
        let (mut tree, _dir) = open(mock, &cs);
        let at = |tree: &mut VirtualTree<Mock>, dir, name: &str| {
            let id = tree.lookup(dir, name).unwrap().unwrap();
            tree.attr(id).unwrap()
        };
        assert_eq!(at(&mut tree, ROOT, "src").kind, Kind::Directory);
        assert_eq!(
            at(&mut tree, ROOT, "README.md"),
            Attr {
                kind: Kind::File { executable: false },
                size: 7,
                mtime_secs: 1_700_000_000
            }
        );
        let bin = tree.lookup(ROOT, "bin").unwrap().unwrap();
        assert_eq!(
            at(&mut tree, bin, "run.sh").kind,
            Kind::File { executable: true }
        );
        assert_eq!(at(&mut tree, ROOT, "link").kind, Kind::Symlink);
        let link = tree.lookup(ROOT, "link").unwrap().unwrap();
        assert_eq!(tree.readlink(link).unwrap(), b"README.md");
        assert!(
            tree.read(link, 0, 10).is_err(),
            "a link is not read as a file"
        );
    }

    #[test]
    fn reads_are_ranges_and_say_when_they_reach_the_end() {
        let mut mock = Mock::default();
        let cs = setup(&mut mock);
        let (mut tree, _dir) = open(mock, &cs);
        let src = tree.lookup(ROOT, "src").unwrap().unwrap();
        let lib = tree.lookup(src, "lib.rs").unwrap().unwrap();
        assert_eq!(tree.read(lib, 0, 4).unwrap(), (b"0123".to_vec(), false));
        assert_eq!(tree.read(lib, 4, 4).unwrap(), (b"4567".to_vec(), false));
        assert_eq!(tree.read(lib, 8, 4).unwrap(), (b"89".to_vec(), true));
        assert_eq!(tree.read(lib, 10, 4).unwrap(), (Vec::new(), true));
        assert_eq!(
            tree.read(lib, 999, 4).unwrap(),
            (Vec::new(), true),
            "past the end"
        );
        assert_eq!(
            tree.read(lib, 0, 100).unwrap(),
            (b"0123456789".to_vec(), true)
        );
        let before = tree.source.requests();
        for off in 0..10 {
            tree.read(lib, off, 1).unwrap();
        }
        assert_eq!(
            tree.source.requests(),
            before,
            "reading in pieces does not fetch again"
        );
        assert!(tree.read(src, 0, 1).is_err(), "a directory is not read");
    }

    #[test]
    fn inodes_are_stable_and_unknown_ones_are_errors() {
        let mut mock = Mock::default();
        let cs = setup(&mut mock);
        let (mut tree, _dir) = open(mock, &cs);
        let a = tree.lookup(ROOT, "src").unwrap().unwrap();
        let b = tree.lookup(ROOT, "src").unwrap().unwrap();
        assert_eq!(a, b);
        let listed: Vec<Inode> = tree
            .readdir(ROOT)
            .unwrap()
            .into_iter()
            .map(|(_, i)| i)
            .collect();
        assert!(
            listed.windows(2).all(|w| w[0] < w[1]),
            "in name order, so a listing can resume after an inode"
        );
        assert!(tree.attr(999).is_err() && tree.attr(0).is_err());
        assert_eq!(tree.parent(ROOT).unwrap(), ROOT);
        assert_eq!(tree.parent(a).unwrap(), ROOT);
        let inner = tree.lookup(a, "util").unwrap().unwrap();
        assert_eq!(tree.parent(inner).unwrap(), a);
        assert!(tree.parent(999).is_err());
        assert!(tree.readdir(999).is_err());
        let file = tree.lookup(ROOT, "README.md").unwrap().unwrap();
        assert!(tree.readdir(file).is_err(), "a file is not a directory");
    }

    #[test]
    fn a_server_that_lies_or_loses_things_is_reported() {
        let mut mock = Mock::default();
        let cs = setup(&mut mock);
        mock.lie_about_trees = true;
        let (mut tree, _dir) = open(mock, &cs);
        assert!(tree.readdir(ROOT).is_err(), "a wrong tree is refused");

        let mut mock = Mock::default();
        let cs = setup(&mut mock);
        mock.blobs.clear();
        let (mut tree, _dir) = open(mock, &cs);
        let id = tree.lookup(ROOT, "README.md").unwrap().unwrap();
        assert!(matches!(tree.attr(id), Err(ClientError::NotFound(_))));
        let ghost = ChangesetId::from_bytes([9; 32]);
        let dir = tempfile::tempdir().unwrap();
        let cache = Arc::new(DiskCache::open(dir.path(), 1 << 20).unwrap());
        assert!(
            VirtualTree::open(Mock::default(), cache, RepoId::new("v").unwrap(), &ghost, 0)
                .is_err()
        );
    }
}
