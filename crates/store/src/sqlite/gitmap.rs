//! The git commit to changeset mapping on SQLite (ADR 0068).

use graftwood_core::{ChangesetId, RepoId};
use rusqlite::{OptionalExtension, params};

use super::SqliteStore;
use crate::StoreError;
use crate::gitmap::{GitCommitMap, GitOid};

impl GitCommitMap for SqliteStore {
    fn record_git_commit(
        &self,
        repo: &RepoId,
        git: GitOid,
        changeset: ChangesetId,
    ) -> Result<(), StoreError> {
        self.with_conn(|conn| {
            // Do the insert and the conflict check in one statement, so two
            // importers racing on the same commit cannot both think they won.
            let inserted = conn
                .prepare_cached(
                    "INSERT INTO git_commits (repo, oid, changeset)
                     VALUES (?1, ?2, ?3)
                     ON CONFLICT (repo, oid) DO NOTHING",
                )?
                .execute(params![
                    repo.as_str(),
                    git.as_bytes(),
                    changeset.as_bytes().as_slice()
                ])?;
            if inserted == 1 {
                return Ok(());
            }
            let raw: Vec<u8> = conn
                .prepare_cached("SELECT changeset FROM git_commits WHERE repo = ?1 AND oid = ?2")?
                .query_row(params![repo.as_str(), git.as_bytes()], |row| row.get(0))?;
            let existing = ChangesetId::from_bytes(super::id_bytes(raw)?);
            if existing == changeset {
                Ok(())
            } else {
                Err(StoreError::GitMappingConflict { git, existing })
            }
        })
    }

    fn changeset_for_git_commit(
        &self,
        repo: &RepoId,
        git: &GitOid,
    ) -> Result<Option<ChangesetId>, StoreError> {
        let raw: Option<Vec<u8>> = self.with_conn(|conn| {
            Ok(conn
                .prepare_cached("SELECT changeset FROM git_commits WHERE repo = ?1 AND oid = ?2")?
                .query_row(params![repo.as_str(), git.as_bytes()], |row| row.get(0))
                .optional()?)
        })?;
        raw.map(|raw| super::id_bytes(raw).map(ChangesetId::from_bytes))
            .transpose()
    }

    fn git_commit_for_changeset(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Option<GitOid>, StoreError> {
        Ok(self
            .git_commits_for_changeset(repo, changeset)?
            .into_iter()
            .next())
    }

    fn git_commits_for_changeset(
        &self,
        repo: &RepoId,
        changeset: &ChangesetId,
    ) -> Result<Vec<GitOid>, StoreError> {
        let raws: Vec<Vec<u8>> = self.with_conn(|conn| {
            let mut statement = conn.prepare_cached(
                "SELECT oid FROM git_commits
                 WHERE repo = ?1 AND changeset = ?2
                 ORDER BY oid",
            )?;
            let rows = statement.query_map(
                params![repo.as_str(), changeset.as_bytes().as_slice()],
                |row| row.get::<_, Vec<u8>>(0),
            )?;
            let mut raws = Vec::new();
            for row in rows {
                raws.push(row?);
            }
            Ok(raws)
        })?;
        raws.into_iter()
            .map(|raw| {
                GitOid::from_bytes(&raw)
                    .map_err(|err| StoreError::backend_msg(format!("stored git object ID: {err}")))
            })
            .collect()
    }

    fn forget_changeset(&self, repo: &RepoId, changeset: &ChangesetId) -> Result<(), StoreError> {
        self.with_conn(|conn| {
            conn.prepare_cached("DELETE FROM git_commits WHERE repo = ?1 AND changeset = ?2")?
                .execute(params![repo.as_str(), changeset.as_bytes().as_slice()])?;
            Ok(())
        })
    }

    fn git_mappings(&self, repo: &RepoId) -> Result<Vec<(GitOid, ChangesetId)>, StoreError> {
        let raws: Vec<(Vec<u8>, Vec<u8>)> = self.with_conn(|conn| {
            let mut statement = conn.prepare_cached(
                "SELECT oid, changeset FROM git_commits WHERE repo = ?1 ORDER BY oid",
            )?;
            let rows = statement.query_map(params![repo.as_str()], |row| {
                Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?))
            })?;
            let mut raws = Vec::new();
            for row in rows {
                raws.push(row?);
            }
            Ok(raws)
        })?;
        raws.into_iter()
            .map(|(oid, changeset)| {
                let oid = GitOid::from_bytes(&oid).map_err(|err| {
                    StoreError::backend_msg(format!("stored git object ID: {err}"))
                })?;
                let changeset = ChangesetId::from_bytes(super::id_bytes(changeset)?);
                Ok((oid, changeset))
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use graftwood_core::ChangesetId;
    use rusqlite::Connection;

    use super::*;
    use crate::conformance;

    fn repo() -> RepoId {
        RepoId::new("gitmap-test").unwrap()
    }

    fn git(byte: u8) -> GitOid {
        GitOid::from_bytes(&[byte; 20]).unwrap()
    }

    fn changeset(byte: u8) -> ChangesetId {
        ChangesetId::from_bytes([byte; 32])
    }

    #[test]
    fn in_memory_git_commit_map_conforms() {
        conformance::git_commit_map(|| SqliteStore::open_in_memory().unwrap());
    }

    #[test]
    fn file_backed_git_commit_map_conforms() {
        conformance::git_commit_map(SqliteStore::open_temp);
    }

    #[test]
    fn mappings_survive_reopening() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("g.db");
        {
            let store = SqliteStore::open(&path).unwrap();
            store
                .record_git_commit(&repo(), git(1), changeset(2))
                .unwrap();
        }
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(
            store.changeset_for_git_commit(&repo(), &git(1)).unwrap(),
            Some(changeset(2))
        );
        assert_eq!(
            store
                .git_commit_for_changeset(&repo(), &changeset(2))
                .unwrap(),
            Some(git(1))
        );
    }

    #[test]
    fn upgrading_a_version_7_database_adds_the_mapping() {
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
                super::super::migrate_to_v5,
                super::super::migrate_to_v6,
                super::super::migrate_to_v7,
            ] {
                step(&tx).unwrap();
            }
            tx.pragma_update(None, "user_version", 7).unwrap();
            tx.commit().unwrap();
        }
        let store = SqliteStore::open(&path).unwrap();
        assert_eq!(
            store.schema_version().unwrap(),
            super::super::SCHEMA_VERSION
        );
        store
            .record_git_commit(&repo(), git(3), changeset(4))
            .unwrap();
    }
}
