//! Refs and the ref-update log on SQLite.

use graftwood_core::{ChangesetId, RefName, RepoId};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

use super::{SqliteStore, id_bytes, sql_int};
use crate::{CasOutcome, RefStore, RefUpdate, StoreError};

fn optional_id(raw: Option<Vec<u8>>) -> Result<Option<ChangesetId>, StoreError> {
    raw.map(|bytes| id_bytes(bytes).map(ChangesetId::from_bytes))
        .transpose()
}

fn ref_name(text: String) -> Result<RefName, StoreError> {
    RefName::new(&text).map_err(|err| {
        StoreError::backend_msg(format!("stored ref name {text:?} is invalid: {err}"))
    })
}

impl RefStore for SqliteStore {
    fn get(&self, repo: &RepoId, name: &RefName) -> Result<Option<ChangesetId>, StoreError> {
        self.with_conn(|conn| {
            let raw: Option<Vec<u8>> = conn
                .prepare_cached("SELECT target FROM refs WHERE repo = ?1 AND name = ?2")?
                .query_row(params![repo.as_str(), name.as_str()], |row| row.get(0))
                .optional()?;
            optional_id(raw)
        })
    }

    fn list(&self, repo: &RepoId) -> Result<Vec<(RefName, ChangesetId)>, StoreError> {
        self.with_conn(|conn| {
            // The default text collation is bytewise, which is the ordering of
            // `RefName`, so the rows come out already sorted.
            let mut stmt =
                conn.prepare_cached("SELECT name, target FROM refs WHERE repo = ?1 ORDER BY name")?;
            let rows = stmt.query_map(params![repo.as_str()], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
            })?;
            let mut refs = Vec::new();
            for row in rows {
                let (name, target) = row?;
                refs.push((ref_name(name)?, ChangesetId::from_bytes(id_bytes(target)?)));
            }
            Ok(refs)
        })
    }

    fn compare_and_swap(
        &self,
        repo: &RepoId,
        name: &RefName,
        expected: Option<ChangesetId>,
        new: Option<ChangesetId>,
    ) -> Result<CasOutcome, StoreError> {
        self.with_conn(|conn| {
            // The read of the current value and the write that depends on it
            // share one write-locked transaction, so no other writer can slip
            // in between them, in this process or another.
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

            let raw: Option<Vec<u8>> = tx
                .prepare_cached("SELECT target FROM refs WHERE repo = ?1 AND name = ?2")?
                .query_row(params![repo.as_str(), name.as_str()], |row| row.get(0))
                .optional()?;
            let current = optional_id(raw)?;
            if current != expected {
                return Ok(CasOutcome::Mismatch { current });
            }
            if current == new {
                return Ok(CasOutcome::Unchanged);
            }

            match new {
                Some(id) => {
                    tx.prepare_cached(
                        "INSERT INTO refs (repo, name, target) VALUES (?1, ?2, ?3)
                         ON CONFLICT (repo, name) DO UPDATE SET target = excluded.target",
                    )?
                    .execute(params![
                        repo.as_str(),
                        name.as_str(),
                        id.as_bytes().as_slice()
                    ])?;
                }
                None => {
                    tx.prepare_cached("DELETE FROM refs WHERE repo = ?1 AND name = ?2")?
                        .execute(params![repo.as_str(), name.as_str()])?;
                }
            }

            let seq: i64 = tx
                .prepare_cached(
                    "SELECT COALESCE(MAX(seq), 0) + 1 FROM ref_updates WHERE repo = ?1",
                )?
                .query_row(params![repo.as_str()], |row| row.get(0))?;
            tx.prepare_cached(
                "INSERT INTO ref_updates (repo, seq, name, old, new)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
            )?
            .execute(params![
                repo.as_str(),
                seq,
                name.as_str(),
                current.as_ref().map(|id| id.as_bytes().as_slice()),
                new.as_ref().map(|id| id.as_bytes().as_slice()),
            ])?;
            tx.commit()?;
            Ok(CasOutcome::Updated { seq: seq as u64 })
        })
    }

    fn ref_updates(
        &self,
        repo: &RepoId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<RefUpdate>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT seq, name, old, new FROM ref_updates
                 WHERE repo = ?1 AND seq > ?2 ORDER BY seq LIMIT ?3",
            )?;
            let rows = stmt.query_map(
                params![repo.as_str(), sql_int(after_seq), sql_int(limit as u64)],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, String>(1)?,
                        row.get::<_, Option<Vec<u8>>>(2)?,
                        row.get::<_, Option<Vec<u8>>>(3)?,
                    ))
                },
            )?;
            let mut updates = Vec::new();
            for row in rows {
                let (seq, name, old, new) = row?;
                updates.push(RefUpdate {
                    seq: seq as u64,
                    name: ref_name(name)?,
                    old: optional_id(old)?,
                    new: optional_id(new)?,
                });
            }
            Ok(updates)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::thread;

    use rusqlite::Connection;

    use super::*;
    use crate::{CasOutcome, conformance};

    fn repo() -> RepoId {
        RepoId::new("refs-test").unwrap()
    }

    fn main_ref() -> RefName {
        RefName::new("main").unwrap()
    }

    fn cid(n: u8) -> ChangesetId {
        ChangesetId::from_bytes([n; 32])
    }

    #[test]
    fn in_memory_ref_store_conforms() {
        conformance::ref_store(|| SqliteStore::open_in_memory().unwrap());
    }

    #[test]
    fn file_backed_ref_store_conforms() {
        conformance::ref_store(SqliteStore::open_temp);
    }

    #[test]
    fn refs_and_their_log_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.db");
        {
            let store = SqliteStore::open(&path).unwrap();
            store
                .compare_and_swap(&repo(), &main_ref(), None, Some(cid(1)))
                .unwrap();
            store
                .compare_and_swap(&repo(), &main_ref(), Some(cid(1)), Some(cid(2)))
                .unwrap();
        }
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(store.get(&repo(), &main_ref()).unwrap(), Some(cid(2)));
        assert_eq!(store.ref_updates(&repo(), 0, 10).unwrap().len(), 2);
        // The log keeps counting where it left off.
        assert_eq!(
            store
                .compare_and_swap(&repo(), &main_ref(), Some(cid(2)), None)
                .unwrap(),
            CasOutcome::Updated { seq: 3 }
        );
    }

    #[test]
    fn upgrading_a_version_2_database_adds_refs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.db");
        {
            let mut conn = Connection::open(&path).unwrap();
            let tx = conn.transaction().unwrap();
            super::super::migrate_to_v1(&tx).unwrap();
            super::super::migrate_to_v2(&tx).unwrap();
            tx.pragma_update(None, "user_version", 2).unwrap();
            tx.commit().unwrap();
        }
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(
            store.schema_version().unwrap(),
            super::super::SCHEMA_VERSION
        );
        assert_eq!(
            store
                .compare_and_swap(&repo(), &main_ref(), None, Some(cid(1)))
                .unwrap(),
            CasOutcome::Updated { seq: 1 }
        );
    }

    #[test]
    fn deletions_are_recorded_with_their_old_value() {
        let store = SqliteStore::open_in_memory().unwrap();
        store
            .compare_and_swap(&repo(), &main_ref(), None, Some(cid(7)))
            .unwrap();
        store
            .compare_and_swap(&repo(), &main_ref(), Some(cid(7)), None)
            .unwrap();
        let log = store.ref_updates(&repo(), 0, 10).unwrap();
        assert_eq!((log[1].old, log[1].new), (Some(cid(7)), None));
    }

    /// Several connections to one file, as several processes would be, race
    /// to create a ref and then to move it.
    #[test]
    fn separate_connections_race_correctly() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.db");
        drop(SqliteStore::open(&path).unwrap());

        let handles: Vec<_> = (0..6u8)
            .map(|t| {
                let path = path.clone();
                thread::spawn(move || {
                    let store = SqliteStore::open(&path).unwrap();
                    let created = matches!(
                        store
                            .compare_and_swap(&repo(), &main_ref(), None, Some(cid(t + 1)))
                            .unwrap(),
                        CasOutcome::Updated { .. }
                    );
                    for i in 0..5u8 {
                        let new = ChangesetId::from_bytes([
                            t + 1,
                            i + 1,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                            9,
                        ]);
                        loop {
                            let current = store.get(&repo(), &main_ref()).unwrap();
                            if let CasOutcome::Updated { .. } = store
                                .compare_and_swap(&repo(), &main_ref(), current, Some(new))
                                .unwrap()
                            {
                                break;
                            }
                        }
                    }
                    created
                })
            })
            .collect();
        let creators = handles
            .into_iter()
            .map(|h| h.join().unwrap())
            .filter(|created| *created)
            .count();
        assert_eq!(creators, 1, "exactly one connection creates the ref");

        let store = SqliteStore::open(&path).unwrap();
        let log = store.ref_updates(&repo(), 0, 1000).unwrap();
        // One creation plus 6 * 5 moves, forming one unbroken chain.
        assert_eq!(log.len(), 31);
        assert_eq!(log[0].old, None);
        for pair in log.windows(2) {
            assert_eq!(pair[1].seq, pair[0].seq + 1);
            assert_eq!(pair[1].old, pair[0].new);
        }
        assert_eq!(
            store.get(&repo(), &main_ref()).unwrap(),
            log.last().unwrap().new
        );
    }
}
