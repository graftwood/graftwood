# Operating graftwood

Everything here is rehearsed by a test (`crates/server/tests/process.rs`: `a_backup_taken_while_serving_restores_to_a_server_that_serves_it`), so a step that changes breaks the build before it breaks a recovery.

## What to protect

| What | Where | Lost means |
|---|---|---|
| The database | `storage.database` (SQLite): the changeset log, refs and their history, trees, derived data | The repository: nothing can be served |
| The blobs | `storage.blobs` (a directory, or an S3 bucket): file contents | Files cannot be read, though history and structure can |
| Configuration, tokens, the policy file | `config.toml`, `auth.tokens`, `auth.policy` | The server cannot start or authenticate. Keep them in your configuration management, not only in the backup |
| Caches and daemons | memory and disk of each tier | Nothing: they refill from the server. Never back them up |

## Backups

```
graftwood-server --config server.toml backup /backups/graftwood
```

Run it on a schedule (hourly is typical). It does not stop or slow the server. It writes `meta.db` (a consistent snapshot) and `blobs/` (every blob file) and a `backup.json`. Repeating it into the same directory copies only blobs that are new, so frequent backups are cheap; keep the directory for as long as you keep the data, and copy it off the machine (another disk, another site) because a backup on the same disk is not a backup.

The order matters and is handled for you: the database snapshot is taken first and blobs after, so every blob the snapshot needs is already in the copy. If you take your own snapshots with other tools, do the same: database first, blobs second.

**S3 blob storage.** The command cannot copy a bucket. Turn on versioning and cross-region replication for the bucket with your provider, and run `backup DEST --metadata-only` for the database. Restore the bucket with the provider's tools, then `restore` the metadata-only backup (it restores the database and verifies it against the bucket; a backup that has blobs needs a configuration whose blob store is a directory).

**Retention and the point you recover to.** You recover to the moment of the last backup: anything landed since is lost from the server (the work is still in people's working copies and in CI). Back up as often as that loss is tolerable. Garbage collection (`gc`) keeps recent objects for `gc.grace_hours`, which is also why a blob copied after a snapshot is always still there.

## Restoring

1. Stop the server (and everything that writes to its storage).
2. Make sure the configuration points where the data should go (`storage.database`, `storage.blobs`).
3. `graftwood-server --config server.toml restore /backups/graftwood`

   It refuses if the database or blob directory exists, so it cannot overwrite live data by mistake. `--force` moves them aside (to `…before-restore-<time>`, never deleted) so you can inspect them. It restores the snapshot and the blobs, opens the database (upgrading its schema if the backup is from an older version; a backup from a *newer* version is refused), and then runs `fsck` on every repository, reading every blob. `--quick` skips reading blobs.
4. Only if it prints `restore complete and verified`, start the server. If it reports problems, do not start it: restore an earlier backup, or see "Damage" below.
5. Start the caches and daemons (they start cold and refill), and tell users that anything landed after the backup time needs landing again.

## Rehearse it

A backup you have not restored is a hope. Once a month (and after any change to storage or configuration), restore the latest backup into a scratch location and look at it:

```
# a scratch configuration with its own paths and ports
graftwood-server --config scratch.toml restore /backups/graftwood
graftwood-server --config scratch.toml &
gw --server localhost:7999 --repo project log -n 5      # recent history is there
```

The restore's own verification is the main check; the second is that real clients read from it. Record the time it took: that is your recovery time.

## Damage and what to do

| What happened | What you see | What to do |
|---|---|---|
| The server host is lost | Nothing answers | New host, install, restore the latest backup (steps above), point DNS or the load balancer at it. Caches and daemons need no restore |
| The database is lost or corrupt | The server will not start, or `fsck` fails | Restore. SQLite's own `PRAGMA integrity_check` is also run on every backup, so a corrupt snapshot is never written |
| Blobs are lost (disk failure, deleted bucket objects) | `fsck` reports `blob … is missing`; reads fail for those files | Restore the blob directory from the backup: `restore --force` brings back both, or copy the missing files from `backups/blobs`. A blob is named by its hash, so a restored file is correct by construction |
| A blob file is damaged | Reads fail with an integrity error; `fsck --blobs` names it | Copy the same file from the backup (the name is the hash) |
| Derived data is wrong or missing | Slow or wrong history, blame or search | `graftwood-server derive verify` then `derive recompute` for the kind. It is always rebuildable and never needs a backup |
| A cache or daemon is lost or poisoned | Hit rate drops; a client reports a failed verification | Restart it empty. Clients verify everything they fetch against its ID, so a bad cache is detected and skipped |
| A token leaked | Unexpected activity from an identity | Delete its line from `auth.tokens` (picked up within a second) and issue a new one with `token new` |
| Something unwanted was landed | `main` has a bad changeset | `gw revert` it and land the revert. History is never rewritten. Moving a ref backwards is an `admin` operation, and kept in the ref update log |
| The disk is full | Writes fail with an unavailable error | Free space with `gc` (dry run first), then add capacity. Reads keep working |

## Routine checks

- `fsck` weekly per repository (add `--blobs` monthly, or after any storage event), and after every restore. Exit code 1 means a problem.
- `gc --dry-run` before `gc`, on a schedule (weekly is typical), and watch `graftwood_rate_limited_total`, `graftwood_slow_requests_total` and each tier's hit rate (`docs/server.md`, `docs/tiers.md`).
- Alert on `/readyz` failing, on the backup job failing or not running, and on the age of the newest backup.
