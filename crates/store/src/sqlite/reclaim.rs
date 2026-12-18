//! Garbage collection support on SQLite.

use graftwood_core::{ChangesetId, LogEntry, RepoId, TreeId};
use rusqlite::params;

use super::{SqliteStore, id_bytes, sql_int};
use crate::{Reclaim, StoreError};

impl Reclaim for SqliteStore {
    fn changeset_ages(
        &self,
        repo: &RepoId,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<(LogEntry, u64)>, StoreError> {
        self.with_conn(|conn| {
            let mut stmt = conn.prepare_cached(
                "SELECT seq, id, created_at FROM changesets
                 WHERE repo = ?1 AND seq > ?2 ORDER BY seq LIMIT ?3",
            )?;
            let rows = stmt.query_map(
                params![repo.as_str(), sql_int(after_seq), sql_int(limit as u64)],
                |row| {
                    Ok((
                        row.get::<_, i64>(0)?,
                        row.get::<_, Vec<u8>>(1)?,
                        row.get::<_, i64>(2)?,
                    ))
                },
            )?;
            let mut out = Vec::new();
            for row in rows {
                let (seq, id, created) = row?;
                out.push((
                    LogEntry {
                        seq: seq as u64,
                        id: ChangesetId::from_bytes(id_bytes(id)?),
                    },
                    created.max(0) as u64,
                ));
            }
            Ok(out)
        })
    }

    fn delete_changesets(&self, repo: &RepoId, ids: &[ChangesetId]) -> Result<u64, StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            // Remember how far the log had got, so positions are never reused
            // by changesets appended later.
            tx.execute(
                "INSERT INTO log_seq (repo, last)
                 SELECT repo, MAX(seq) FROM changesets WHERE repo = ?1 GROUP BY repo
                 ON CONFLICT (repo) DO UPDATE SET last = MAX(last, excluded.last)",
                params![repo.as_str()],
            )?;
            let mut removed = 0u64;
            for id in ids {
                let id = id.as_bytes().as_slice();
                tx.execute(
                    "DELETE FROM changeset_parents WHERE repo = ?1 AND child = ?2",
                    params![repo.as_str(), id],
                )?;
                tx.execute(
                    "DELETE FROM derived WHERE repo = ?1 AND id = ?2",
                    params![repo.as_str(), id],
                )?;
                removed += tx.execute(
                    "DELETE FROM changesets WHERE repo = ?1 AND id = ?2",
                    params![repo.as_str(), id],
                )? as u64;
            }
            tx.commit()?;
            Ok(removed)
        })
    }

    fn list_trees(
        &self,
        repo: &RepoId,
        after: Option<&TreeId>,
        limit: usize,
    ) -> Result<Vec<(TreeId, u64)>, StoreError> {
        self.with_conn(|conn| {
            let after: Vec<u8> = after.map_or_else(Vec::new, |a| a.as_bytes().to_vec());
            let mut stmt = conn.prepare_cached(
                "SELECT id, touched_at FROM trees
                 WHERE repo = ?1 AND id > ?2 ORDER BY id LIMIT ?3",
            )?;
            let rows = stmt.query_map(
                params![repo.as_str(), after, sql_int(limit as u64)],
                |row| Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, i64>(1)?)),
            )?;
            let mut out = Vec::new();
            for row in rows {
                let (id, touched) = row?;
                out.push((TreeId::from_bytes(id_bytes(id)?), touched.max(0) as u64));
            }
            Ok(out)
        })
    }

    fn delete_trees(&self, repo: &RepoId, ids: &[TreeId]) -> Result<u64, StoreError> {
        self.with_conn(|conn| {
            let tx = conn.transaction()?;
            let mut removed = 0u64;
            for id in ids {
                removed += tx.execute(
                    "DELETE FROM trees WHERE repo = ?1 AND id = ?2",
                    params![repo.as_str(), id.as_bytes().as_slice()],
                )? as u64;
            }
            tx.commit()?;
            Ok(removed)
        })
    }
}

#[cfg(test)]
mod tests {
    use crate::{SqliteStore, conformance};

    #[test]
    fn in_memory_reclaim_conforms() {
        conformance::reclaim(|| SqliteStore::open_in_memory().unwrap());
    }

    #[test]
    fn file_backed_reclaim_conforms() {
        conformance::reclaim(SqliteStore::open_temp);
    }

    #[test]
    fn upgrading_a_version_6_database_dates_what_it_holds_as_new() {
        // Existing rows must count as new, so that the first collection after
        // an upgrade does not treat years of history as old.
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.db");
        {
            let mut conn = rusqlite::Connection::open(&path).unwrap();
            let tx = conn.transaction().unwrap();
            super::super::migrate_to_v1(&tx).unwrap();
            super::super::migrate_to_v2(&tx).unwrap();
            super::super::migrate_to_v3(&tx).unwrap();
            super::super::migrate_to_v4(&tx).unwrap();
            super::super::migrate_to_v5(&tx).unwrap();
            super::super::migrate_to_v6(&tx).unwrap();
            tx.execute(
                "INSERT INTO changesets (repo, seq, id, encoded, generation)
                 VALUES ('r', 1, zeroblob(32), x'00', 1)",
                [],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO trees (repo, id, encoded) VALUES ('r', zeroblob(32), x'00')",
                [],
            )
            .unwrap();
            tx.pragma_update(None, "user_version", 6).unwrap();
            tx.commit().unwrap();
        }
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(
            store.schema_version().unwrap(),
            super::super::SCHEMA_VERSION
        );
        let repo = graftwood_core::RepoId::new("r").unwrap();
        let now = crate::unix_now();
        let ages = crate::Reclaim::changeset_ages(&store, &repo, 0, 10).unwrap();
        assert_eq!(ages.len(), 1);
        assert!(ages[0].1 + 60 >= now && ages[0].1 <= now + 60, "{ages:?}");
        let trees = crate::Reclaim::list_trees(&store, &repo, None, 10).unwrap();
        assert_eq!(trees.len(), 1);
        assert!(trees[0].1 + 60 >= now, "{trees:?}");
    }
}
