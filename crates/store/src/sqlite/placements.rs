//! Placements in SQLite.

use graftwood_core::RepoId;
use rusqlite::{TransactionBehavior, params};

use super::SqliteStore;
use crate::{ObjectKind, Placement, PlacementStore, StoreError};

impl PlacementStore for SqliteStore {
    fn add_placements(&self, repo: &RepoId, placements: &[Placement]) -> Result<(), StoreError> {
        if placements.is_empty() {
            return Ok(());
        }
        self.with_conn(|conn| {
            let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
            {
                let mut insert = tx.prepare_cached(
                    "INSERT OR IGNORE INTO placements (repo, kind, id, path) VALUES (?1, ?2, ?3, ?4)",
                )?;
                for p in placements {
                    insert.execute(params![
                        repo.as_str(),
                        p.kind.code(),
                        p.id.as_slice(),
                        p.path.as_str()
                    ])?;
                }
            }
            tx.commit()?;
            Ok(())
        })
    }

    fn placements(
        &self,
        repo: &RepoId,
        kind: ObjectKind,
        id: &[u8; 32],
    ) -> Result<Vec<String>, StoreError> {
        self.with_conn(|conn| {
            let mut query = conn.prepare_cached(
                "SELECT path FROM placements WHERE repo = ?1 AND kind = ?2 AND id = ?3",
            )?;
            let rows = query
                .query_map(params![repo.as_str(), kind.code(), id.as_slice()], |row| {
                    row.get::<_, String>(0)
                })?;
            Ok(rows.collect::<Result<Vec<_>, _>>()?)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::conformance;

    #[test]
    fn in_memory_placement_store_conforms() {
        conformance::placement_store(|| SqliteStore::open_in_memory().unwrap());
    }

    #[test]
    fn file_backed_placement_store_conforms() {
        conformance::placement_store(SqliteStore::open_temp);
    }

    #[test]
    fn placements_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.db");
        let repo = RepoId::new("p").unwrap();
        SqliteStore::open(&path)
            .unwrap()
            .add_placements(
                &repo,
                &[Placement {
                    kind: ObjectKind::Blob,
                    id: [7; 32],
                    path: "a/b".into(),
                }],
            )
            .unwrap();
        let again = SqliteStore::open(&path).unwrap();
        assert_eq!(
            again.placements(&repo, ObjectKind::Blob, &[7; 32]).unwrap(),
            vec!["a/b".to_owned()]
        );
    }
}
