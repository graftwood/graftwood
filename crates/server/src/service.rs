//! The server's implementation of [`ObjectService`] (task 3.8).
//!
//! Everything that comes back has been verified against the ID it was stored
//! under, so damaged storage is reported as an error and never returned as
//! data. A missing object is `Ok(None)`.

use graftwood_core::{Blob, BlobId, Changeset, ChangesetId, RepoId, Tree, TreeId};
use graftwood_proto::ObjectService;
use graftwood_store::{BlobStore, MetaStore, TreeStore};

use crate::{Server, ServerError};

impl<B: BlobStore, M: MetaStore> ObjectService for Server<B, M> {
    type Error = ServerError;

    fn get_changeset(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<Option<Changeset>, ServerError> {
        self.find_changeset(repo, id)
    }

    fn get_root_tree(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Option<TreeId>, ServerError> {
        match self.tree_at(repo, changeset) {
            Ok(root) => Ok(Some(root)),
            Err(ServerError::MissingChangeset(missing)) if missing == *changeset => Ok(None),
            Err(err) => Err(err),
        }
    }

    fn get_tree(&self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>, ServerError> {
        Ok(TreeStore::get_tree(self.meta(), repo, id)?)
    }

    fn get_blob(&self, repo: &RepoId, id: &BlobId) -> Result<Option<Blob>, ServerError> {
        Ok(BlobStore::get(self.blobs(), repo, id)?)
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::fmt::Debug;

    use graftwood_core::{TreeEntry, frame};

    use super::*;
    use crate::InMemoryServer;
    use crate::testutil::*;

    /// A full checkout using nothing but the service interface.
    fn checkout<S: ObjectService>(
        service: &S,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> BTreeMap<String, Vec<u8>>
    where
        S::Error: Debug,
    {
        fn walk<S: ObjectService>(
            service: &S,
            repo: &RepoId,
            tree: &TreeId,
            prefix: &str,
            out: &mut BTreeMap<String, Vec<u8>>,
        ) where
            S::Error: Debug,
        {
            let tree = service.get_tree(repo, tree).unwrap().expect("tree exists");
            for (name, entry) in tree.iter() {
                match entry {
                    TreeEntry::File { blob, .. } => {
                        let blob = service.get_blob(repo, blob).unwrap().expect("blob exists");
                        out.insert(format!("{prefix}{name}"), blob.into_content());
                    }
                    TreeEntry::Dir(sub) => {
                        walk(service, repo, sub, &format!("{prefix}{name}/"), out)
                    }
                }
            }
        }
        let root = service
            .get_root_tree(repo, changeset)
            .unwrap()
            .expect("changeset exists");
        let mut files = BTreeMap::new();
        walk(service, repo, &root, "", &mut files);
        files
    }

    #[test]
    fn a_checkout_needs_only_the_service_interface() {
        let server = InMemoryServer::in_memory();
        let c1 = make(
            &server,
            &[],
            &[
                ("README", "hello"),
                ("src/lib.rs", "pub fn f() {}"),
                ("src/deep/er/x", "x"),
            ],
            &[],
            "first",
        );
        let c2 = make(
            &server,
            &[c1],
            &[("README", "hello, world"), ("new", "n")],
            &["src/deep/er/x"],
            "second",
        );

        let at_c1 = checkout(&server, &repo(), &c1);
        assert_eq!(at_c1.len(), 3);
        assert_eq!(at_c1["README"], b"hello");
        assert_eq!(at_c1["src/deep/er/x"], b"x");

        let at_c2 = checkout(&server, &repo(), &c2);
        assert_eq!(
            at_c2.keys().map(String::as_str).collect::<Vec<_>>(),
            ["README", "new", "src/lib.rs"]
        );
        assert_eq!(at_c2["README"], b"hello, world");
    }

    #[test]
    fn changesets_come_back_as_stored() {
        let server = InMemoryServer::in_memory();
        let c = make(&server, &[], &[("f", "1")], &[], "msg");
        let got = server.get_changeset(&repo(), &c).unwrap().unwrap();
        assert_eq!(got.id(), c);
        assert_eq!(got.message(), "msg");
    }

    #[test]
    fn missing_objects_are_none_not_errors() {
        let server = InMemoryServer::in_memory();
        assert_eq!(
            server
                .get_changeset(&repo(), &ChangesetId::from_bytes([1; 32]))
                .unwrap(),
            None
        );
        assert_eq!(
            server
                .get_root_tree(&repo(), &ChangesetId::from_bytes([1; 32]))
                .unwrap(),
            None
        );
        assert_eq!(
            server
                .get_tree(&repo(), &TreeId::from_bytes([2; 32]))
                .unwrap(),
            None
        );
        assert!(
            server
                .get_blob(&repo(), &BlobId::from_bytes([3; 32]))
                .unwrap()
                .is_none()
        );
    }

    #[test]
    fn repositories_are_separate() {
        let server = InMemoryServer::in_memory();
        let c = make(&server, &[], &[("f", "1")], &[], "c");
        let other = RepoId::new("someone-else").unwrap();
        let root = server.get_root_tree(&repo(), &c).unwrap().unwrap();
        assert_eq!(server.get_changeset(&other, &c).unwrap(), None);
        assert_eq!(server.get_root_tree(&other, &c).unwrap(), None);
        assert_eq!(server.get_tree(&other, &root).unwrap(), None);
    }

    #[test]
    fn large_blobs_come_back_whole() {
        let server = InMemoryServer::in_memory();
        let big: Vec<u8> = (0..3_000_000u32)
            .map(|i| (i.wrapping_mul(2654435761) >> 24) as u8)
            .collect();
        let id = server.upload_blob(&repo(), big.clone()).unwrap();
        assert_eq!(
            server.get_blob(&repo(), &id).unwrap().unwrap().content(),
            big
        );
    }

    #[test]
    fn a_damaged_blob_is_an_error_not_data() {
        let server = InMemoryServer::in_memory();
        let id = server
            .upload_blob(&repo(), b"the real content".to_vec())
            .unwrap();
        // Storage now holds someone else's frame under this ID.
        let impostor = frame::encode(b"an impostor").unwrap();
        let fresh = InMemoryServer::in_memory();
        BlobStore::put_frame(fresh.blobs(), &repo(), &id, &impostor).unwrap();
        assert!(fresh.get_blob(&repo(), &id).is_err());
        // The healthy store still answers.
        assert!(server.get_blob(&repo(), &id).unwrap().is_some());
    }

    #[test]
    fn the_root_tree_matches_the_trees_the_server_reads_back() {
        let server = InMemoryServer::in_memory();
        let c = make(&server, &[], &[("a/b", "1")], &[], "c");
        let root = server.get_root_tree(&repo(), &c).unwrap().unwrap();
        assert_eq!(root, server.tree_at(&repo(), &c).unwrap());
        let tree = server.get_tree(&repo(), &root).unwrap().unwrap();
        assert_eq!(tree.id(), root, "trees verify against their IDs");
    }
}
