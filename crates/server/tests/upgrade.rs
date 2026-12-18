//! Storage format upgrades and downgrade refusal (task 11.21).
//!
//! A package upgrade never migrates data destructively: the schema is upgraded
//! in place by the store (tested there per migration), and a binary older than
//! the database refuses clearly instead of opening it.

use graftwood_store::SqliteStore;

#[test]
fn a_newer_database_is_refused_rather_than_opened() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("meta.db");
    let version = {
        let store = SqliteStore::open(&path).unwrap();
        store.schema_version().unwrap()
    };
    {
        let conn = rusqlite::Connection::open(&path).unwrap();
        conn.pragma_update(None, "user_version", i64::from(version) + 1)
            .unwrap();
    }
    let err = match SqliteStore::open(&path) {
        Ok(_) => panic!("a newer database was opened"),
        Err(err) => err.to_string(),
    };
    assert!(
        err.contains("newer than this build supports"),
        "downgrade must refuse clearly, got: {err}"
    );
}

#[test]
fn reopening_the_current_schema_keeps_the_version() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("meta.db");
    let first = SqliteStore::open(&path).unwrap();
    let version = first.schema_version().unwrap();
    drop(first);
    let second = SqliteStore::open(&path).unwrap();
    assert_eq!(second.schema_version().unwrap(), version);
}
