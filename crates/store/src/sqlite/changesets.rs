//! The changeset log on SQLite.

use graftwood_core::integrity::verify_changeset;
use graftwood_core::{Changeset, ChangesetId, RepoId};
use rusqlite::{OptionalExtension, TransactionBehavior, params};

use super::{SqliteStore, id_bytes, sql_int};
use crate::{Appended, ChangesetLog, LogEntry, StoreError};

impl ChangesetLog for SqliteStore {
    fn append(&self, repo: &RepoId, changeset: &Changeset) -> Result<Appended, StoreError> {
        let id = changeset.id();
        let encoded = changeset.encode();
        self.with_conn(|conn| {
            // IMMEDIATE takes the write lock now, so the existence checks, the
            // sequence number and the insert cannot interleave with another
            // writer, in this process or any other.
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;

            let existing: Option<i64> = tx
                .prepare_cached("SELECT seq FROM changesets WHERE repo = ?1 AND id = ?2")?
                .query_row(params![repo.as_str(), id.as_bytes().as_slice()], |row| {
                    row.get(0)
                })
                .optional()?;
            if let Some(seq) = existing {
                return Ok(Appended {
                    entry: LogEntry {
                        seq: seq as u64,
                        id,
                    },
                    is_new: false,
                });
            }

            for parent in changeset.parents() {
                let present = tx
                    .prepare_cached("SELECT 1 FROM changesets WHERE repo = ?1 AND id = ?2")?
                    .exists(params![repo.as_str(), parent.as_bytes().as_slice()])?;
                if !present {
                    return Err(StoreError::MissingParent(*parent));
                }
            }

            let seq: i64 = tx
                .prepare_cached("SELECT COALESCE(MAX(seq), 0) + 1 FROM changesets WHERE repo = ?1")?
                .query_row(params![repo.as_str()], |row| row.get(0))?;
            tx.prepare_cached(
                "INSERT INTO changesets (repo, seq, id, encoded) VALUES (?1, ?2, ?3, ?4)",
            )?
            .execute(params![
                repo.as_str(),
                seq,
                id.as_bytes().as_slice(),
                encoded.as_slice()
            ])?;
            tx.commit()?;
            Ok(Appended {
                entry: LogEntry {
                    seq: seq as u64,
                    id,
                },
                is_new: true,
            })
        })
    }

    fn get(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<Changeset>, StoreError> {
        let encoded: Option<Vec<u8>> = self.with_conn(|conn| {
            Ok(conn
                .prepare_cached("SELECT encoded FROM changesets WHERE repo = ?1 AND id = ?2")?
                .query_row(params![repo.as_str(), id.as_bytes().as_slice()], |row| {
                    row.get(0)
                })
                .optional()?)
        })?;
        match encoded {
            Some(bytes) => Ok(Some(verify_changeset(id, &bytes)?)),
            None => Ok(None),
        }
    }

    fn contains(&self, repo: &RepoId, id: &ChangesetId) -> Result<bool, StoreError> {
        self.with_conn(|conn| {
            Ok(conn
                .prepare_cached("SELECT 1 FROM changesets WHERE repo = ?1 AND id = ?2")?
                .exists(params![repo.as_str(), id.as_bytes().as_slice()])?)
        })
    }

    fn scan(
        &self,
        repo: &RepoId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<LogEntry>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT seq, id FROM changesets
                 WHERE repo = ?1 AND seq > ?2 ORDER BY seq LIMIT ?3",
            )?;
            let rows = stmt.query_map(
                params![repo.as_str(), sql_int(after_seq), sql_int(limit as u64)],
                |row| Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?)),
            )?;
            let mut entries = Vec::new();
            for row in rows {
                let (seq, id) = row?;
                entries.push(LogEntry {
                    seq: seq as u64,
                    id: ChangesetId::from_bytes(id_bytes(id)?),
                });
            }
            Ok(entries)
        })
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::thread;

    use graftwood_core::{BlobId, Change, FileMode, RepoPath};

    use super::*;
    use crate::conformance;

    /// A file-backed store that deletes its directory when dropped.
    struct Temp {
        store: SqliteStore,
        _dir: tempfile::TempDir,
    }

    impl Temp {
        fn new() -> Self {
            let dir = tempfile::tempdir().unwrap();
            let store = SqliteStore::open(dir.path().join("graftwood.db")).unwrap();
            Self { store, _dir: dir }
        }
    }

    impl ChangesetLog for Temp {
        fn append(&self, repo: &RepoId, cs: &Changeset) -> Result<Appended, StoreError> {
            self.store.append(repo, cs)
        }

        fn get(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<Changeset>, StoreError> {
            self.store.get(repo, id)
        }

        fn contains(&self, repo: &RepoId, id: &ChangesetId) -> Result<bool, StoreError> {
            self.store.contains(repo, id)
        }

        fn scan(
            &self,
            repo: &RepoId,
            after: u64,
            limit: usize,
        ) -> Result<Vec<LogEntry>, StoreError> {
            self.store.scan(repo, after, limit)
        }
    }

    fn repo() -> RepoId {
        RepoId::new("sqlite-test").unwrap()
    }

    fn changeset(parents: &[ChangesetId], tag: &str) -> Changeset {
        Changeset::new(
            parents.to_vec(),
            vec![Change::Upsert {
                path: RepoPath::new("f").unwrap(),
                blob: BlobId::of(tag.as_bytes()),
                mode: FileMode::Regular,
            }],
            "tester".into(),
            tag.into(),
            1,
        )
        .unwrap()
    }

    #[test]
    fn in_memory_changeset_log_conforms() {
        conformance::changeset_log(|| SqliteStore::open_in_memory().unwrap());
    }

    #[test]
    fn file_backed_changeset_log_conforms() {
        conformance::changeset_log(Temp::new);
    }

    #[test]
    fn the_log_survives_reopening_and_keeps_counting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graftwood.db");
        let root = changeset(&[], "root");
        let child = changeset(&[root.id()], "child");
        {
            let store = SqliteStore::open(&path).unwrap();
            store.append(&repo(), &root).unwrap();
            store.append(&repo(), &child).unwrap();
        }
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(
            store.get(&repo(), &child.id()).unwrap(),
            Some(child.clone())
        );
        assert!(!store.append(&repo(), &root).unwrap().is_new);
        let next = store
            .append(&repo(), &changeset(&[child.id()], "next"))
            .unwrap();
        assert_eq!(next.entry.seq, 3);
    }

    #[test]
    fn corrupted_rows_are_reported_not_returned() {
        let store = SqliteStore::open_in_memory().unwrap();
        let cs = changeset(&[], "root");
        store.append(&repo(), &cs).unwrap();

        // Damage the stored bytes behind the store's back.
        store
            .with_conn(|conn| {
                conn.execute("UPDATE changesets SET encoded = X'00112233'", [])?;
                Ok(())
            })
            .unwrap();
        let err = store.get(&repo(), &cs.id()).unwrap_err();
        assert!(matches!(err, StoreError::Integrity(_)), "{err}");
    }

    #[test]
    fn separate_connections_to_one_file_stay_consistent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("graftwood.db");
        let root = changeset(&[], "root");
        SqliteStore::open(&path)
            .unwrap()
            .append(&repo(), &root)
            .unwrap();

        // Four independent connections, as four processes would have.
        let handles: Vec<_> = (0..4)
            .map(|t| {
                let path = path.clone();
                let root_id = root.id();
                thread::spawn(move || {
                    let store = SqliteStore::open(&path).unwrap();
                    for i in 0..10 {
                        let cs = changeset(&[root_id], &format!("c{t} i{i}"));
                        assert!(store.append(&repo(), &cs).unwrap().is_new);
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }

        let store = Arc::new(SqliteStore::open(&path).unwrap());
        let all = store.scan(&repo(), 0, 1000).unwrap();
        assert_eq!(all.len(), 41);
        let seqs: Vec<u64> = all.iter().map(|e| e.seq).collect();
        assert_eq!(seqs, (1..=41).collect::<Vec<u64>>());
    }
}
