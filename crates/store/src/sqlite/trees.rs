//! Tree objects on SQLite.

use graftwood_core::integrity::verify_tree;
use graftwood_core::{RepoId, Tree, TreeId};
use rusqlite::{OptionalExtension, params};

use super::SqliteStore;
use crate::{StoreError, TreeStore};

impl TreeStore for SqliteStore {
    fn put_tree(&self, repo: &RepoId, tree: &Tree) -> Result<TreeId, StoreError> {
        let id = tree.id();
        let encoded = tree.encode();
        self.with_conn(|conn| {
            conn.prepare_cached(
                "INSERT INTO trees (repo, id, encoded, touched_at)
                 VALUES (?1, ?2, ?3, CAST(strftime('%s', 'now') AS INTEGER))
                 ON CONFLICT (repo, id) DO UPDATE SET touched_at = excluded.touched_at",
            )?
            .execute(params![
                repo.as_str(),
                id.as_bytes().as_slice(),
                encoded.as_slice()
            ])?;
            Ok(())
        })?;
        Ok(id)
    }

    fn get_tree(&self, repo: &RepoId, id: &TreeId) -> Result<Option<Tree>, StoreError> {
        let encoded: Option<Vec<u8>> = self.with_conn(|conn| {
            Ok(conn
                .prepare_cached("SELECT encoded FROM trees WHERE repo = ?1 AND id = ?2")?
                .query_row(params![repo.as_str(), id.as_bytes().as_slice()], |row| {
                    row.get(0)
                })
                .optional()?)
        })?;
        match encoded {
            Some(bytes) => Ok(Some(verify_tree(id, &bytes)?)),
            None => Ok(None),
        }
    }

    fn contains_tree(&self, repo: &RepoId, id: &TreeId) -> Result<bool, StoreError> {
        self.with_conn(|conn| {
            Ok(conn
                .prepare_cached("SELECT 1 FROM trees WHERE repo = ?1 AND id = ?2")?
                .exists(params![repo.as_str(), id.as_bytes().as_slice()])?)
        })
    }
}

#[cfg(test)]
mod tests {
    use graftwood_core::{BlobId, FileMode, Name, TreeEntry};
    use rusqlite::Connection;

    use super::*;
    use crate::conformance;

    fn repo() -> RepoId {
        RepoId::new("trees-test").unwrap()
    }

    fn tree() -> Tree {
        Tree::from_iter([(
            Name::new("f").unwrap(),
            TreeEntry::File {
                blob: BlobId::of(b"x"),
                mode: FileMode::Regular,
            },
        )])
    }

    #[test]
    fn in_memory_tree_store_conforms() {
        conformance::tree_store(|| SqliteStore::open_in_memory().unwrap());
    }

    #[test]
    fn file_backed_tree_store_conforms() {
        conformance::tree_store(SqliteStore::open_temp);
    }

    #[test]
    fn trees_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.db");
        let id = SqliteStore::open(&path)
            .unwrap()
            .put_tree(&repo(), &tree())
            .unwrap();
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(store.get_tree(&repo(), &id).unwrap(), Some(tree()));
    }

    #[test]
    fn damaged_rows_are_reported_not_returned() {
        let store = SqliteStore::open_in_memory().unwrap();
        let id = store.put_tree(&repo(), &tree()).unwrap();
        store
            .with_conn(|conn| {
                conn.execute("UPDATE trees SET encoded = X'0101ff'", [])?;
                Ok(())
            })
            .unwrap();
        let err = store.get_tree(&repo(), &id).unwrap_err();
        assert!(matches!(err, StoreError::Integrity(_)), "{err}");
    }

    #[test]
    fn upgrading_a_version_4_database_adds_trees() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            let tx = conn.transaction().unwrap();
            for step in [
                super::super::migrate_to_v1,
                super::super::migrate_to_v2,
                super::super::migrate_to_v3,
                super::super::migrate_to_v4,
            ] {
                step(&tx).unwrap();
            }
            tx.pragma_update(None, "user_version", 4).unwrap();
            tx.commit().unwrap();
        }
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(
            store.schema_version().unwrap(),
            super::super::SCHEMA_VERSION
        );
        assert!(store.put_tree(&repo(), &tree()).is_ok());
    }
}
