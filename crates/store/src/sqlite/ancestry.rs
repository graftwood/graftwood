//! The ancestry index on SQLite: generation numbers and parent links.

use graftwood_core::{Changeset, ChangesetId, RepoId};
use rusqlite::{OptionalExtension, Transaction, params};

use super::{SqliteStore, id_bytes};
use crate::{AncestryIndex, StoreError};

impl AncestryIndex for SqliteStore {
    fn generation(&self, repo: &RepoId, id: &ChangesetId) -> Result<Option<u64>, StoreError> {
        self.with_conn(|conn| {
            let generation: Option<i64> = conn
                .prepare_cached("SELECT generation FROM changesets WHERE repo = ?1 AND id = ?2")?
                .query_row(params![repo.as_str(), id.as_bytes().as_slice()], |row| {
                    row.get(0)
                })
                .optional()?;
            match generation {
                Some(g) if g >= 1 => Ok(Some(g as u64)),
                Some(g) => Err(StoreError::backend_msg(format!(
                    "stored generation {g} for {id} is not valid"
                ))),
                None => Ok(None),
            }
        })
    }

    fn parents(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<Option<Vec<ChangesetId>>, StoreError> {
        self.with_conn(|conn| {
            let exists = conn
                .prepare_cached("SELECT 1 FROM changesets WHERE repo = ?1 AND id = ?2")?
                .exists(params![repo.as_str(), id.as_bytes().as_slice()])?;
            if !exists {
                return Ok(None);
            }
            let mut stmt = conn.prepare_cached(
                "SELECT parent FROM changeset_parents
                 WHERE repo = ?1 AND child = ?2 ORDER BY ord",
            )?;
            let rows = stmt.query_map(params![repo.as_str(), id.as_bytes().as_slice()], |row| {
                row.get::<_, Vec<u8>>(0)
            })?;
            let mut parents = Vec::new();
            for row in rows {
                parents.push(ChangesetId::from_bytes(id_bytes(row?)?));
            }
            Ok(Some(parents))
        })
    }
}

/// Number of changesets handled per query during the backfill.
const BACKFILL_BATCH: i64 = 1000;

/// Fill in generation numbers and parent links for changesets stored before
/// the ancestry index existed. Rows are visited in log order, so every parent
/// already has its generation when its children are reached.
pub(super) fn backfill(tx: &Transaction<'_>) -> rusqlite::Result<()> {
    let mut last_repo = String::new();
    let mut last_seq: i64 = 0;
    loop {
        let batch: Vec<(String, i64, Vec<u8>, Vec<u8>)> = {
            let mut stmt = tx.prepare(
                "SELECT repo, seq, id, encoded FROM changesets
                 WHERE repo > ?1 OR (repo = ?1 AND seq > ?2)
                 ORDER BY repo, seq LIMIT ?3",
            )?;
            stmt.query_map(params![last_repo, last_seq, BACKFILL_BATCH], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?
            .collect::<Result<_, _>>()?
        };
        let Some((repo, seq, ..)) = batch.last().cloned() else {
            return Ok(());
        };

        for (repo, _seq, id, encoded) in &batch {
            let changeset = Changeset::decode(encoded).map_err(|err| {
                rusqlite::Error::FromSqlConversionFailure(
                    3,
                    rusqlite::types::Type::Blob,
                    Box::new(err),
                )
            })?;
            let mut generation: i64 = 0;
            for (ord, parent) in changeset.parents().iter().enumerate() {
                let parent_generation: i64 = tx.query_row(
                    "SELECT generation FROM changesets WHERE repo = ?1 AND id = ?2",
                    params![repo, parent.as_bytes().as_slice()],
                    |row| row.get(0),
                )?;
                generation = generation.max(parent_generation);
                tx.execute(
                    "INSERT INTO changeset_parents (repo, child, ord, parent)
                     VALUES (?1, ?2, ?3, ?4)",
                    params![repo, id, ord as i64, parent.as_bytes().as_slice()],
                )?;
            }
            tx.execute(
                "UPDATE changesets SET generation = ?3 WHERE repo = ?1 AND id = ?2",
                params![repo, id, generation + 1],
            )?;
        }
        last_repo = repo;
        last_seq = seq;
    }
}

#[cfg(test)]
mod tests {
    use graftwood_core::{BlobId, Change, FileMode, RepoPath};
    use rusqlite::Connection;

    use super::*;
    use crate::conformance;
    use crate::{ChangesetLog, SqliteStore};

    fn repo(name: &str) -> RepoId {
        RepoId::new(name).unwrap()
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
    fn in_memory_ancestry_conforms() {
        conformance::ancestry_index(|| SqliteStore::open_in_memory().unwrap());
    }

    #[test]
    fn file_backed_ancestry_conforms() {
        conformance::ancestry_index(SqliteStore::open_temp);
    }

    #[test]
    fn ancestry_survives_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.db");
        let r = repo("ancestry");
        let root = changeset(&[], "root");
        let child = changeset(&[root.id()], "child");
        {
            let store = SqliteStore::open(&path).unwrap();
            store.append(&r, &root).unwrap();
            store.append(&r, &child).unwrap();
        }
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(store.generation(&r, &child.id()).unwrap(), Some(2));
        assert_eq!(
            store.parents(&r, &child.id()).unwrap(),
            Some(vec![root.id()])
        );
    }

    /// Build a database exactly as version 1 of the schema left it: changesets
    /// stored with no generation numbers or parent links.
    fn write_v1_database(path: &std::path::Path, repos: &[(&str, &[&Changeset])]) {
        let mut conn = Connection::open(path).unwrap();
        let tx = conn.transaction().unwrap();
        super::super::migrate_to_v1(&tx).unwrap();
        for (repo, changesets) in repos {
            for (i, cs) in changesets.iter().enumerate() {
                tx.execute(
                    "INSERT INTO changesets (repo, seq, id, encoded) VALUES (?1, ?2, ?3, ?4)",
                    params![
                        repo,
                        i as i64 + 1,
                        cs.id().as_bytes().as_slice(),
                        cs.encode()
                    ],
                )
                .unwrap();
            }
        }
        tx.pragma_update(None, "user_version", 1).unwrap();
        tx.commit().unwrap();
    }

    #[test]
    fn upgrading_a_version_1_database_backfills_the_index() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.db");

        // chain: root <- a <- b, plus a side root and a merge of b and side
        let root = changeset(&[], "root");
        let a = changeset(&[root.id()], "a");
        let b = changeset(&[a.id()], "b");
        let side = changeset(&[], "side");
        let merge = changeset(&[side.id(), b.id()], "merge");
        let other_root = changeset(&[], "other repo root");
        write_v1_database(
            &path,
            &[
                ("first", &[&root, &a, &b, &side, &merge]),
                ("second", &[&other_root]),
            ],
        );

        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(
            store.schema_version().unwrap(),
            super::super::SCHEMA_VERSION
        );

        let first = repo("first");
        let expected = [(&root, 1), (&a, 2), (&b, 3), (&side, 1), (&merge, 4)];
        for (cs, generation) in expected {
            assert_eq!(
                store.generation(&first, &cs.id()).unwrap(),
                Some(generation),
                "{}",
                cs.message()
            );
            assert_eq!(
                store.parents(&first, &cs.id()).unwrap().as_deref(),
                Some(cs.parents()),
                "{}",
                cs.message()
            );
        }
        // Merge parent order survived the backfill.
        assert_eq!(
            store.parents(&first, &merge.id()).unwrap(),
            Some(vec![side.id(), b.id()])
        );
        let second = repo("second");
        assert_eq!(
            store.generation(&second, &other_root.id()).unwrap(),
            Some(1)
        );
        assert_eq!(store.generation(&second, &root.id()).unwrap(), None);

        // Old data still reads, and new appends continue the log and the index.
        assert_eq!(store.get(&first, &b.id()).unwrap(), Some(b.clone()));
        let next = changeset(&[merge.id()], "next");
        assert_eq!(store.append(&first, &next).unwrap().entry.seq, 6);
        assert_eq!(store.generation(&first, &next.id()).unwrap(), Some(5));
    }

    #[test]
    fn backfill_handles_more_than_one_batch() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.db");
        let count = (BACKFILL_BATCH as usize) * 2 + 7;
        let mut chain: Vec<Changeset> = Vec::new();
        for i in 0..count {
            let parents: Vec<ChangesetId> = chain.last().map(|c| c.id()).into_iter().collect();
            chain.push(changeset(&parents, &format!("link {i}")));
        }
        let refs: Vec<&Changeset> = chain.iter().collect();
        write_v1_database(&path, &[("long", &refs)]);

        let store = SqliteStore::open(&path).unwrap();
        let r = repo("long");
        for (i, cs) in chain.iter().enumerate().step_by(97) {
            assert_eq!(store.generation(&r, &cs.id()).unwrap(), Some(i as u64 + 1));
        }
        let last = chain.last().unwrap();
        assert_eq!(
            store.generation(&r, &last.id()).unwrap(),
            Some(count as u64)
        );
    }

    #[test]
    fn a_damaged_row_fails_the_upgrade_and_leaves_version_1_intact() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.db");
        let root = changeset(&[], "root");
        write_v1_database(&path, &[("r", &[&root])]);
        let raw = Connection::open(&path).unwrap();
        raw.execute("UPDATE changesets SET encoded = X'deadbeef'", [])
            .unwrap();
        drop(raw);

        assert!(SqliteStore::open(&path).is_err());
        // The failed migration rolled back completely.
        let raw = Connection::open(&path).unwrap();
        let version: u32 = raw
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        assert_eq!(version, 1);
        let has_parents_table: bool = raw
            .prepare("SELECT 1 FROM sqlite_master WHERE name = 'changeset_parents'")
            .unwrap()
            .exists([])
            .unwrap();
        assert!(!has_parents_table);
    }
}
