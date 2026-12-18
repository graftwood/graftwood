//! Recording where objects are put, for access control (ADR 0048).
//!
//! Trees and blobs are fetched by hash, which does not say where in the
//! repository they live. So whenever a changeset is created, the server notes
//! the file path of each blob it names and the directory path of each tree on
//! the way down to its changes. Reading an object is allowed if reading any
//! of its places is.

use std::collections::{BTreeMap, HashMap};

use graftwood_core::{Change, ChangesetId, RepoId, Tree, TreeEntry, TreeId};
use graftwood_store::{BlobStore, ChangesetLog, MetaStore, ObjectKind, Placement, TreeStore};

use crate::{Server, ServerError};

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// Record the placements of a changeset whose result has root tree `root`.
    pub(crate) fn record_placements(
        &self,
        repo: &RepoId,
        root: &TreeId,
        changes: &[Change],
    ) -> Result<(), ServerError> {
        let mut placements = Vec::new();
        let mut loaded: HashMap<TreeId, Tree> = HashMap::new();
        // Directory path to its tree, for every directory above a change.
        let mut dirs: BTreeMap<String, TreeId> = BTreeMap::new();
        dirs.insert(String::new(), *root);

        for change in changes {
            if let Change::Upsert { path, blob, .. } = change {
                placements.push(Placement {
                    kind: ObjectKind::Blob,
                    id: *blob.as_bytes(),
                    path: path.as_str().to_owned(),
                });
            }
            let components: Vec<&str> = change.path().components().collect();
            let mut here = Some(*root);
            let mut dir_path = String::new();
            for name in &components[..components.len() - 1] {
                if !dir_path.is_empty() {
                    dir_path.push('/');
                }
                dir_path.push_str(name);
                here = match here {
                    None => None,
                    Some(id) => {
                        if let std::collections::hash_map::Entry::Vacant(slot) = loaded.entry(id) {
                            let tree = TreeStore::get_tree(self.meta(), repo, &id)?
                                .ok_or(ServerError::MissingTree(id))?;
                            slot.insert(tree);
                        }
                        match loaded[&id].get(name) {
                            Some(TreeEntry::Dir(child)) => Some(*child),
                            _ => None,
                        }
                    }
                };
                match here {
                    Some(id) => {
                        dirs.insert(dir_path.clone(), id);
                    }
                    // A deletion removed the directory: nothing is there now.
                    None => break,
                }
            }
        }
        for (path, id) in dirs {
            placements.push(Placement {
                kind: ObjectKind::Tree,
                id: *id.as_bytes(),
                path,
            });
        }
        self.meta().add_placements(repo, &placements)?;
        Ok(())
    }

    /// Record placements for every changeset already in the repository, for
    /// data written before they were kept. Safe to repeat. Returns how many
    /// changesets were indexed.
    pub fn reindex_placements(&self, repo: &RepoId) -> Result<u64, ServerError> {
        let mut after = 0;
        let mut count = 0;
        loop {
            let page = ChangesetLog::scan(self.meta(), repo, after, 500)?;
            let Some(last) = page.last() else {
                return Ok(count);
            };
            after = last.seq;
            for entry in &page {
                self.reindex_one(repo, &entry.id)?;
                count += 1;
            }
        }
    }

    fn reindex_one(&self, repo: &RepoId, id: &ChangesetId) -> Result<(), ServerError> {
        let changeset =
            ChangesetLog::get(self.meta(), repo, id)?.ok_or(ServerError::MissingChangeset(*id))?;
        let root = self.tree_at(repo, id)?;
        self.record_placements(repo, &root, changeset.changes())
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeSet;
    use std::sync::Arc;

    use graftwood_core::BlobId;
    use graftwood_store::{ChangesetLog, MemoryStore, PlacementStore};

    use super::*;
    use crate::testutil::*;
    use crate::{InMemoryServer, Server};

    /// Every (kind, id, path) in the full tree of a changeset.
    fn walk(
        server: &InMemoryServer,
        root: &TreeId,
        dir: &str,
        out: &mut BTreeSet<(ObjectKind, [u8; 32], String)>,
    ) {
        out.insert((ObjectKind::Tree, *root.as_bytes(), dir.to_owned()));
        let tree = TreeStore::get_tree(server.meta(), &repo(), root)
            .unwrap()
            .unwrap();
        for (name, entry) in tree.iter() {
            let path = if dir.is_empty() {
                name.as_str().to_owned()
            } else {
                format!("{dir}/{name}", name = name.as_str())
            };
            match entry {
                TreeEntry::File { blob, .. } => {
                    out.insert((ObjectKind::Blob, *blob.as_bytes(), path));
                }
                TreeEntry::Dir(id) => walk(server, id, &path, out),
            }
        }
    }

    fn history() -> (InMemoryServer, Vec<ChangesetId>) {
        let s = InMemoryServer::in_memory();
        let c1 = make(
            &s,
            &[],
            &[
                ("README.md", "readme"),
                ("src/lib.rs", "lib"),
                ("src/deep/er/x.rs", "x"),
                ("docs/a.md", "same"),
                ("docs/b.md", "same"),
            ],
            &[],
            "1",
        );
        let c2 = make(&s, &[c1], &[("src/deep/er/y.rs", "y")], &[], "2");
        // A whole directory goes away, and a file moves.
        let c3 = make(
            &s,
            &[c2],
            &[("moved.rs", "lib")],
            &["src/lib.rs", "docs/a.md", "docs/b.md"],
            "3",
        );
        let c4 = make(
            &s,
            &[c3],
            &[("src/new/n.rs", "n")],
            &["src/deep/er/x.rs"],
            "4",
        );
        // A branch and a merge.
        let b = make(&s, &[c2], &[("branch/only.txt", "branch")], &[], "b");
        let m = make(&s, &[c4, b], &[("merged.txt", "m")], &[], "m");
        (s, vec![c1, c2, c3, c4, b, m])
    }

    fn recorded(
        server: &InMemoryServer,
        wanted: &BTreeSet<(ObjectKind, [u8; 32], String)>,
    ) -> Vec<String> {
        wanted
            .iter()
            .filter(|(kind, id, path)| {
                !server
                    .meta()
                    .placements(&repo(), *kind, id)
                    .unwrap()
                    .contains(path)
            })
            .map(|(k, id, p)| format!("{k:?} {} {p:?}", BlobId::from_bytes(*id)))
            .collect()
    }

    #[test]
    fn every_object_of_every_revision_is_placed_where_it_is() {
        let (s, ids) = history();
        for id in &ids {
            let root = s.tree_at(&repo(), id).unwrap();
            let mut wanted = BTreeSet::new();
            walk(&s, &root, "", &mut wanted);
            let missing = recorded(&s, &wanted);
            assert!(missing.is_empty(), "{id}: not placed: {missing:?}");
        }
    }

    #[test]
    fn a_blob_in_two_places_has_both() {
        let (s, _) = history();
        let mut paths = s
            .meta()
            .placements(&repo(), ObjectKind::Blob, BlobId::of(b"same").as_bytes())
            .unwrap();
        paths.sort();
        assert_eq!(paths, ["docs/a.md", "docs/b.md"]);
        let mut moved = s
            .meta()
            .placements(&repo(), ObjectKind::Blob, BlobId::of(b"lib").as_bytes())
            .unwrap();
        moved.sort();
        assert_eq!(
            moved,
            ["moved.rs", "src/lib.rs"],
            "moving keeps the old place too"
        );
    }

    #[test]
    fn indexing_existing_data_finds_what_recording_would_have() {
        let (s, ids) = history();
        // The same repository in a store that never recorded placements.
        let old = Arc::new(MemoryStore::new());
        let bare = Server::new(Arc::clone(&old), Arc::clone(&old));
        for entry in ChangesetLog::scan(s.meta(), &repo(), 0, 1000).unwrap() {
            let cs = ChangesetLog::get(s.meta(), &repo(), &entry.id)
                .unwrap()
                .unwrap();
            for change in cs.changes() {
                if let Change::Upsert { blob, .. } = change {
                    let blob = BlobStore::get(s.blobs(), &repo(), blob).unwrap().unwrap();
                    BlobStore::put(&*old, &repo(), &blob).unwrap();
                }
            }
            old.append(&repo(), &cs).unwrap();
        }
        let root = bare.tree_at(&repo(), &ids[5]).unwrap();
        let mut wanted = BTreeSet::new();
        walk(&s, &root, "", &mut wanted);
        assert!(
            wanted.iter().any(|(k, id, _)| bare
                .meta()
                .placements(&repo(), *k, id)
                .unwrap()
                .is_empty()),
            "nothing was recorded before indexing"
        );
        assert_eq!(bare.reindex_placements(&repo()).unwrap(), ids.len() as u64);
        for id in &ids {
            let root = bare.tree_at(&repo(), id).unwrap();
            let mut wanted = BTreeSet::new();
            walk(&bare, &root, "", &mut wanted);
            assert!(recorded(&bare, &wanted).is_empty(), "{id}");
        }
        // Indexing twice changes nothing.
        assert_eq!(bare.reindex_placements(&repo()).unwrap(), ids.len() as u64);
    }
}
