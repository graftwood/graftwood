# 0057: Backup, restore and disaster recovery

Status: Proposed. Roadmap: 8.6. Chosen by Claude while building Phase 8, awaiting confirmation.

## Context

The repository lives in two places: a SQLite database (the changeset log, refs, trees, derived data) and a blob store. They must be recoverable together, from a running server, by someone under stress. Blobs are immutable and named by hash; the database changes constantly.

## Decision

`backup DEST` and `restore SRC` are subcommands of `graftwood-server`, and `docs/operations.md` is the runbook.

- A backup is a directory: a consistent snapshot of the database made with SQLite's `VACUUM INTO` (works on a live database, produces one compact file, and is checked with `PRAGMA integrity_check` before it is accepted), a copy of every blob file, and a manifest with a format number and the schema version.
- **The database is snapshotted first, blobs second.** A snapshot only names blobs that already exist, and blobs are removed only by `gc`, which keeps recent ones (ADR 0055), so the copy always has every blob the snapshot needs. This is what makes it safe without stopping the server.
- **Backups are incremental for free**: a blob with the same name and size is the same blob, so a repeat backup copies only what is new. The snapshot and manifest are replaced last, so an interrupted backup never looks complete.
- **Restore refuses to overwrite.** If the database or blob directory exists it stops; `--force` renames them aside (never deletes). It rejects a backup from a newer format or schema, restores, opens the database (upgrading an older schema through the normal migrations), and runs the integrity checker (ADR 0056) on every repository, reading every blob unless `--quick`. It exits 0 only if everything is clean, and says not to start the server otherwise.
- **S3 blob storage is not copied** by graftwood. The command refuses without `--metadata-only`, so a partial backup is never taken by accident, and the runbook says to use the provider's versioning and replication.
- Caches and daemons are never backed up: they hold nothing that is not on the server (ADR 0042).
- The rehearsal is a test: back up a running server, kill it and delete its data, restore, start a server on the result and read the history through a client.

## Consequences

- Recovery point is the time of the last backup; recovery time is a copy plus a full read of the blobs. Both are the operator's to tune by schedule.
- A backup is only as good as its last restore, so the runbook has a rehearsal routine and the restore itself verifies.
- Restoring blobs to S3, and point-in-time recovery between backups, are left to the storage provider.
