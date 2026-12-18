# Wire protocol

This is the byte-level protocol between graftwood clients and servers (ADR 0020). The code in `crates/proto/src/wire/` implements it, and the tests there pin it, including golden byte strings. It reuses the primitives of the canonical object encoding (`docs/encoding.md`): `varint`, `bytes`, `str` and `id`.

## Connection

A connection is a reliable byte stream: TCP (optionally inside TLS) or a unix socket. It carries **frames** in both directions. The client speaks first.

1. The client sends a **client hello** frame.
2. The server answers with a **server hello** frame. If it rejects the client it closes the connection after sending it.
3. The client sends **request** frames. The server sends one **reply** frame for each, in the order the requests arrived. A client may send the next request before the previous reply arrives, but a server handles one connection's requests one at a time.

Either side closes the connection when it is done. A connection that sends nothing for longer than the server's idle timeout is closed.

## Frames

```
length   u32, big-endian, the number of payload bytes
payload  that many bytes
```

A receiver checks `length` against its limit before reading the payload and reads the payload as it arrives, so a claimed length reserves no memory. A frame over the limit ends the connection. The server states its limit in its hello. The default is 257 MiB, which holds the largest blob (256 MiB, ADR 0010) plus its framing.

## Hello

Client hello payload:

```
marker       bytes, the 13 bytes "graftwood-rpc"
versions     varint count, then that many varints: protocol versions the client speaks
client       str, a name for logs, such as "gw 0.1.0"
credentials  bytes, opaque, passed to the server's authenticator (empty for none)
```

Server hello payload:

```
status       u8: 0 accepted, 1 rejected
accepted:    version (varint, the highest both sides speak), server (str), max_frame (varint)
rejected:    an error, as in a reply (see below)
```

Versions `1` to `5` exist. Version 2 adds operations 25 to 28, version 3 adds operation 29 (`UploadBlobs`), version 4 adds operations 30 to 32 for the git import mapping, and version 5 adds operation 33 (`CanReadAll`, the full-read check export asks first); none changes anything else, so an older client works against a newer server, and a newer client works against an older server except for the operations the older version lacks (the client library refuses to send them, and falls back to uploading blobs one at a time). A server answers an operation the connection's version lacks with `BadRequest` and keeps the connection open. A client whose versions share none with the server's is rejected with `UnsupportedVersion`, and the message lists what the server speaks. A hello without the marker is rejected as `BadRequest`.

## Requests

```
request id   varint, chosen by the client, echoed in the reply
operation    u8
fields       depend on the operation
```

Repositories are `str` names (ADR 0004). `Option<X>` is a `u8` of 0 (absent) or 1 followed by the value. A list is a varint count then the elements. A bool is a `u8` of 0 or 1. Anything else in those positions is invalid.

| Op | Request | Fields |
|---|---|---|
| 0 | Ping | none |
| 1 | GetChangeset | repo, changeset id |
| 2 | GetRootTree | repo, changeset id |
| 3 | GetTree | repo, tree id |
| 4 | GetBlob | repo, blob id |
| 5 | UploadBlob | repo, blob id, frame (`bytes`: a storage frame, see `core::frame`) |
| 6 | MissingBlobs | repo, list of blob ids |
| 7 | CreateChangeset | repo, parents (list of ids), changes (list), author (`str`), message (`str`), timestamp (`i64`) |
| 8 | GetRef | repo, ref name (`str`) |
| 9 | ListRefs | repo |
| 10 | MoveRef | repo, ref name, expected (`Option<id>`), new id, mode (u8: 0 fast-forward only, 1 force) |
| 11 | DeleteRef | repo, ref name, expected id |
| 12 | RefUpdates | repo, after_seq (varint), limit (varint), wait_millis (varint) |
| 13 | Land | repo, tip id, target ref name |
| 14 | Merge | repo, ours id, theirs id, author, message, timestamp |
| 15 | Rebase | repo, changeset id, onto id |
| 16 | RebaseStack | repo, tip id, onto id |
| 17 | Revert | repo, target id, onto id, author, message, timestamp |
| 18 | History | repo, start id, mode (u8: 0 first parent, 1 all), cursor (`Option<bytes>`), limit (varint) |
| 19 | DiffChangesets | repo, from id, to id |
| 20 | DiffAgainstMergeBase | repo, target id, tip id |
| 21 | MergeBases | repo, a id, b id |
| 22 | IsAncestor | repo, ancestor id, descendant id |
| 23 | IsLanded | repo, changeset id |
| 24 | ListUnlanded | repo, after_seq (varint), limit (varint) |
| 25 | PathHistory (v2) | repo, start id, path (`str`), cursor (`Option<bytes>`, a 32-byte id), limit (varint) |
| 26 | Blame (v2) | repo, changeset id, path (`str`) |
| 27 | CopiesIn (v2) | repo, changeset id |
| 28 | SearchPaths (v2) | repo, changeset id, pattern (`str`), case_insensitive (bool), cursor (`Option<bytes>`, a path), limit (varint) |
| 29 | UploadBlobs (v3) | repo, list of (blob id, frame `bytes`); the reply is the same as for UploadBlob, sent once every blob is durable |
| 30 | ChangesetsForGit (v4) | repo, list of git object ids (`bytes`: 20 or 32 bytes) |
| 31 | GitForChangesets (v4) | repo, list of changeset ids |
| 32 | RecordGitCommits (v4) | repo, list of (git object id, changeset id) |
| 33 | CanReadAll (v5) | repo |

A **change** in `CreateChangeset` is a path (`str`), a tag (`u8`), and for tags 0 to 2 a blob id. Tags 0, 1 and 2 are an upsert of a regular file, an executable file or a symlink, and tag 3 is a delete (no blob id). This matches the changeset encoding in `docs/encoding.md`.

## Replies

```
request id   varint, the id of the request being answered
status       u8: 0 ok, 1 error
ok:          kind (u8), then the answer
error:       code (u8), message (str), id (Option<32 raw bytes>)
```

An answer's **kind** usually equals the operation number of the request. The exceptions are `MoveRef` and `DeleteRef`, which answer with kind 10 (a ref move); `IsAncestor`, `IsLanded` and `CanReadAll`, which answer with kind 22 (a bool); and `UploadBlob`/`UploadBlobs`, which answer with kind 5 (an uploaded blob). The answers:

| Kind | Answer |
|---|---|
| 0 | none (Pong) |
| 1 | `Option<changeset>` as its canonical encoding in a `bytes` |
| 2 | `Option<tree id>` |
| 3 | `Option<tree>` as its canonical encoding in a `bytes` |
| 4 | `Option<frame>`: a blob's storage frame in a `bytes` |
| 5 | none (Uploaded) |
| 6 | list of blob ids |
| 7 | created changeset: id, seq (varint), is_new (bool) |
| 8 | `Option<changeset id>` |
| 9 | list of (ref name, changeset id) |
| 10 | ref move: tag 0 moved (seq varint), 1 unchanged, 2 mismatch (`Option<id>`) |
| 12 | list of ref updates: seq (varint), name, old (`Option<id>`), new (`Option<id>`) |
| 13 | land outcome: tag 0 landed (tip id, rebased varint, attempts varint), 1 already landed (head id), 2 conflicts (at id, list of conflicts), 3 contended (attempts varint) |
| 14 | merge outcome: tag 0 up to date, 1 fast-forward (id), 2 merged (created), 3 conflicts |
| 15 | rebase outcome: tag 0 already based, 1 already applied, 2 rebased (created), 3 conflicts |
| 16 | stack rebase: tag 0 already included, 1 nothing to apply, 2 rebased (tip id, rebased varint), 3 conflicts (at id, list of conflicts) |
| 17 | revert outcome: tag 0 reverted (created), 1 nothing to revert, 2 conflicts |
| 18 | history page: list of (id, changeset in a `bytes`), next cursor (`Option<bytes>`) |
| 19 | list of diff entries |
| 20 | base (`Option<id>`), list of diff entries |
| 21 | list of changeset ids |
| 22 | bool |
| 24 | unlanded page: list of (seq varint, id), scanned_to (varint), complete (bool) |
| 25 | path history page: list of (id, changeset in a `bytes`), next cursor (`Option<bytes>`), scanned (varint) |
| 26 | `Option<blame>`: tag 0 lines (list of runs: origin id, origin_line varint, len varint), 1 too large, 2 binary |
| 27 | list of copy records: destination (`str`), source (`str`), kind (u8: 0 rename, 1 copy), similarity (u8, 0 to 100) |
| 28 | search page: list of (path `str`, blob id, mode u8), next cursor (`Option<bytes>`), scanned (varint) |
| 30 | list of `Option<changeset id>`, aligned with the request |
| 31 | list (aligned with the request) of lists of git object ids (`bytes`, 20 or 32) |
| 32 | count of entries newly recorded (varint) |

A **conflict** is a path (`str`) then three `Option<entry>` for the base, ours and theirs sides. An **entry** is a tag (0 file: blob id and mode `u8`; 1 directory: tree id). A **diff entry** is a tag (0 added, 1 removed, 2 modified), a path, and the file or files (`blob id, mode u8`), with the old file first when both are present.

## Errors

| Code | Meaning |
|---|---|
| 1 Internal | A server failure the client cannot fix. Details are in the server's log, not the reply. |
| 2 BadRequest | The request was malformed or not understood. |
| 3 IdMismatch | Uploaded content does not hash to the claimed id. |
| 4 TooLarge | A blob or frame is over a size limit. |
| 5 MissingBlob | A changeset refers to a blob that was not uploaded. `id` is the blob. |
| 6 MissingChangeset | A named changeset does not exist. `id` is it. |
| 7 InvalidChange | The changes do not apply to the tree. |
| 8 InvalidChangeset | The fields of a new changeset are inconsistent. |
| 9 RefNotAllowed | Only `main` and `release/*` may be refs. |
| 10 RefNotDeletable | `main` cannot be deleted. |
| 11 NotFastForward | A ref move would discard history. |
| 12 MultipleMergeBases | The histories have several merge bases. |
| 13 CannotRebase | A root or a merge cannot be rebased. |
| 14 BadCursor | A history cursor was not valid. |
| 15 LimitExceeded | A request was over a configured limit. |
| 16 Unauthorized | Authentication failed or is required. |
| 17 UnsupportedVersion | No protocol version in common. |
| 18 Unavailable | The server is shutting down or at capacity. Retrying later is safe. |
| 19 Forbidden | The caller is authenticated but not permitted to do this (ADR 0048). Not retryable. A client from before this code sees an unknown code and treats it as `Internal`. |
| 20 RateLimited | The caller is over a rate limit or quota (ADR 0054). The message says how long to wait. Retryable. A client from before this code treats it as `Internal`. |
| 21 GitMappingConflict | A git commit is already mapped to a different changeset (ADR 0068). A client from before this code treats it as `Internal`. |

A code a receiver does not know is treated as `Internal`. Expected outcomes (a lost race, a merge conflict, a missing object) are not errors: they are ordinary answers.

## Rules for decoders

Every field is bounded by the bytes that are actually in the message. A count that the remaining bytes could not possibly satisfy is rejected before anything is reserved. A message with bytes left over is rejected. Unknown operations, kinds, tags and statuses are rejected. A request that cannot be decoded gets a `BadRequest` reply (with request id 0 if even the id could not be read) and the connection stays open, since frames delimit messages.

## Changing the protocol

The full policy (what may change within a version, how long a version is supported, the upgrade order) is in `docs/compatibility.md`.

A change that alters the meaning of an existing byte string needs a new protocol version, and the server keeps speaking the old one for as long as it supports it. New operations get new numbers and are added in a new version, so an old client never sees a number it does not know. The version is negotiated in the hello.
