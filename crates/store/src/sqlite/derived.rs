//! Derived data on SQLite.

use graftwood_core::{ChangesetId, RepoId};
use rusqlite::{OptionalExtension, params};

use super::SqliteStore;
use crate::{DerivedStore, StoreError, validate_derived_kind};

impl DerivedStore for SqliteStore {
    fn get(
        &self,
        repo: &RepoId,
        kind: &str,
        version: u32,
        id: &ChangesetId,
    ) -> Result<Option<Vec<u8>>, StoreError> {
        validate_derived_kind(kind)?;
        self.with_conn(|conn| {
            Ok(conn
                .prepare_cached(
                    "SELECT value FROM derived
                     WHERE repo = ?1 AND kind = ?2 AND version = ?3 AND id = ?4",
                )?
                .query_row(
                    params![repo.as_str(), kind, version, id.as_bytes().as_slice()],
                    |row| row.get(0),
                )
                .optional()?)
        })
    }

    fn put(
        &self,
        repo: &RepoId,
        kind: &str,
        version: u32,
        id: &ChangesetId,
        value: &[u8],
    ) -> Result<(), StoreError> {
        validate_derived_kind(kind)?;
        self.with_conn(|conn| {
            conn.prepare_cached(
                "INSERT INTO derived (repo, kind, version, id, value)
                 VALUES (?1, ?2, ?3, ?4, ?5)
                 ON CONFLICT (repo, kind, version, id) DO UPDATE SET value = excluded.value",
            )?
            .execute(params![
                repo.as_str(),
                kind,
                version,
                id.as_bytes().as_slice(),
                value
            ])?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use rusqlite::Connection;

    use super::*;
    use crate::conformance;

    fn repo() -> RepoId {
        RepoId::new("derived-test").unwrap()
    }

    fn cid(n: u8) -> ChangesetId {
        ChangesetId::from_bytes([n; 32])
    }

    #[test]
    fn in_memory_derived_store_conforms() {
        conformance::derived_store(|| SqliteStore::open_in_memory().unwrap());
    }

    #[test]
    fn file_backed_derived_store_conforms() {
        conformance::derived_store(SqliteStore::open_temp);
    }

    #[test]
    fn values_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.db");
        {
            let store = SqliteStore::open(&path).unwrap();
            store
                .put(&repo(), "blame", 3, &cid(1), b"computed once")
                .unwrap();
        }
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(
            store.get(&repo(), "blame", 3, &cid(1)).unwrap().as_deref(),
            Some(&b"computed once"[..])
        );
        assert_eq!(store.get(&repo(), "blame", 2, &cid(1)).unwrap(), None);
    }

    #[test]
    fn upgrading_a_version_3_database_adds_derived_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            let tx = conn.transaction().unwrap();
            super::super::migrate_to_v1(&tx).unwrap();
            super::super::migrate_to_v2(&tx).unwrap();
            super::super::migrate_to_v3(&tx).unwrap();
            tx.pragma_update(None, "user_version", 3).unwrap();
            tx.commit().unwrap();
        }
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(
            store.schema_version().unwrap(),
            super::super::SCHEMA_VERSION
        );
        store.put(&repo(), "blame", 1, &cid(1), b"x").unwrap();
        assert!(store.get(&repo(), "blame", 1, &cid(1)).unwrap().is_some());
    }

    #[test]
    fn large_values_are_stored_whole() {
        let store = SqliteStore::open_temp();
        let value: Vec<u8> = (0..4_000_000u32).map(|i| (i % 251) as u8).collect();
        store.put(&repo(), "skip-list", 1, &cid(1), &value).unwrap();
        assert_eq!(
            store.get(&repo(), "skip-list", 1, &cid(1)).unwrap(),
            Some(value)
        );
    }

    #[test]
    fn separate_connections_write_independently() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.db");
        drop(SqliteStore::open(&path).unwrap());
        let handles: Vec<_> = (0..4u8)
            .map(|t| {
                let path = path.clone();
                thread::spawn(move || {
                    let store = SqliteStore::open(&path).unwrap();
                    for i in 0..25u8 {
                        let value = format!("{t}/{i}");
                        store
                            .put(
                                &repo(),
                                "blame",
                                u32::from(t),
                                &cid(i + 1),
                                value.as_bytes(),
                            )
                            .unwrap();
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let store = SqliteStore::open(&path).unwrap();
        for t in 0..4u8 {
            for i in 0..25u8 {
                let got = store
                    .get(&repo(), "blame", u32::from(t), &cid(i + 1))
                    .unwrap();
                assert_eq!(got.as_deref(), Some(format!("{t}/{i}").as_bytes()));
            }
        }
    }
}
