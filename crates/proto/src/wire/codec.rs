//! Encoding and decoding of messages (ADR 0020, `docs/wire.md`).
//!
//! The same primitives as the canonical object encoding (ADR 0005) are used:
//! LEB128 varints, length-prefixed strings and byte strings, and raw 32-byte
//! IDs. Everything decoded is bounded by the bytes actually present: a count
//! or a length is checked against what is left in the message before anything
//! is reserved for it, and a message with bytes left over is rejected.

use graftwood_core::encoding::{DecodeError, Reader, Writer};
use graftwood_core::{
    BlobId, Change, Changeset, ChangesetId, FileMode, GitOid, LogEntry, RefName, RefUpdate, RepoId,
    RepoPath, Tree, TreeId,
};

use super::error::{ErrorCode, WireError};
use super::message::{ClientHello, Reply, Request, Response, ServerHello};
use crate::types::*;

/// Protocol versions this crate speaks.
pub const SUPPORTED_VERSIONS: &[u16] = &[1, 2, 3, 4, 5];

/// Supported versions that are to be removed (ADR 0052). A server logs a
/// warning when a client negotiates one, so operators can find old clients
/// before the version goes. A version is listed for at least two releases
/// before it is removed from [`SUPPORTED_VERSIONS`].
pub const DEPRECATED_VERSIONS: &[u16] = &[];

/// The marker that opens every hello, so a stray connection is recognised.
pub const MAGIC: &[u8] = b"graftwood-rpc";

type R<T> = Result<T, DecodeError>;

fn bad(field: &'static str) -> DecodeError {
    DecodeError::InvalidValue { field }
}

// ---------------------------------------------------------------------------
// Primitives

fn put_bool(w: &mut Writer, value: bool) {
    w.u8(u8::from(value));
}

fn get_bool(r: &mut Reader<'_>) -> R<bool> {
    match r.u8()? {
        0 => Ok(false),
        1 => Ok(true),
        _ => Err(bad("boolean")),
    }
}

fn put_opt<T>(w: &mut Writer, value: &Option<T>, put: impl FnOnce(&mut Writer, &T)) {
    match value {
        Some(v) => {
            w.u8(1);
            put(w, v);
        }
        None => {
            w.u8(0);
        }
    }
}

fn get_opt<T>(r: &mut Reader<'_>, get: impl FnOnce(&mut Reader<'_>) -> R<T>) -> R<Option<T>> {
    match r.u8()? {
        0 => Ok(None),
        1 => get(r).map(Some),
        _ => Err(bad("option tag")),
    }
}

/// A count of elements that each take at least `min_bytes`. A count the
/// remaining bytes cannot possibly satisfy is rejected, so nothing is reserved
/// for it.
fn get_count(r: &mut Reader<'_>, min_bytes: usize) -> R<usize> {
    let count = r.varint()?;
    let fits = usize::try_from(count)
        .ok()
        .filter(|count| count.saturating_mul(min_bytes.max(1)) <= r.remaining());
    fits.ok_or(DecodeError::UnexpectedEof)
}

fn put_seq<T>(w: &mut Writer, items: &[T], mut put: impl FnMut(&mut Writer, &T)) {
    w.varint(items.len() as u64);
    for item in items {
        put(w, item);
    }
}

fn get_seq<T>(
    r: &mut Reader<'_>,
    min_bytes: usize,
    mut get: impl FnMut(&mut Reader<'_>) -> R<T>,
) -> R<Vec<T>> {
    let count = get_count(r, min_bytes)?;
    let mut out = Vec::with_capacity(count);
    for _ in 0..count {
        out.push(get(r)?);
    }
    Ok(out)
}

macro_rules! id_codec {
    ($put:ident, $get:ident, $ty:ident) => {
        fn $put(w: &mut Writer, id: &$ty) {
            w.id(id.as_bytes());
        }

        fn $get(r: &mut Reader<'_>) -> R<$ty> {
            Ok($ty::from_bytes(r.id()?))
        }
    };
}

id_codec!(put_cid, get_cid, ChangesetId);
id_codec!(put_bid, get_bid, BlobId);
id_codec!(put_tid, get_tid, TreeId);

fn put_git_oid(w: &mut Writer, oid: &GitOid) {
    w.bytes(oid.as_bytes());
}

fn get_git_oid(r: &mut Reader<'_>) -> R<GitOid> {
    GitOid::from_bytes(r.bytes()?).map_err(|_| bad("git object ID"))
}

fn put_repo(w: &mut Writer, repo: &RepoId) {
    w.str(repo.as_str());
}

fn get_repo(r: &mut Reader<'_>) -> R<RepoId> {
    RepoId::new(r.str()?).map_err(|_| bad("repository name"))
}

fn put_ref_name(w: &mut Writer, name: &RefName) {
    w.str(name.as_str());
}

fn get_ref_name(r: &mut Reader<'_>) -> R<RefName> {
    RefName::new(r.str()?).map_err(|_| bad("ref name"))
}

fn get_path(r: &mut Reader<'_>) -> R<RepoPath> {
    RepoPath::new(r.str()?).map_err(DecodeError::from)
}

fn put_mode(w: &mut Writer, mode: FileMode) {
    w.u8(mode.tag());
}

fn get_mode(r: &mut Reader<'_>) -> R<FileMode> {
    let tag = r.u8()?;
    FileMode::from_tag(tag).ok_or(DecodeError::UnknownTag {
        field: "file mode",
        tag,
    })
}

fn put_file_entry(w: &mut Writer, f: &FileEntry) {
    put_bid(w, &f.blob);
    put_mode(w, f.mode);
}

fn get_file_entry(r: &mut Reader<'_>) -> R<FileEntry> {
    Ok(FileEntry {
        blob: get_bid(r)?,
        mode: get_mode(r)?,
    })
}

// ---------------------------------------------------------------------------
// Data types

fn put_changeset(w: &mut Writer, cs: &Changeset) {
    w.bytes(&cs.encode());
}

fn get_changeset(r: &mut Reader<'_>) -> R<Changeset> {
    Changeset::decode(r.bytes()?)
}

fn put_tree(w: &mut Writer, tree: &Tree) {
    w.bytes(&tree.encode());
}

fn get_tree(r: &mut Reader<'_>) -> R<Tree> {
    Tree::decode(r.bytes()?)
}

const DELETE_TAG: u8 = 3;

fn put_change(w: &mut Writer, change: &Change) {
    match change {
        Change::Upsert { path, blob, mode } => {
            w.str(path.as_str()).u8(mode.tag());
            put_bid(w, blob);
        }
        Change::Delete { path } => {
            w.str(path.as_str()).u8(DELETE_TAG);
        }
    }
}

fn get_change(r: &mut Reader<'_>) -> R<Change> {
    let path = get_path(r)?;
    let tag = r.u8()?;
    if tag == DELETE_TAG {
        return Ok(Change::Delete { path });
    }
    let mode = FileMode::from_tag(tag).ok_or(DecodeError::UnknownTag {
        field: "change",
        tag,
    })?;
    Ok(Change::Upsert {
        path,
        blob: get_bid(r)?,
        mode,
    })
}

fn put_new_changeset(w: &mut Writer, n: &NewChangeset) {
    put_seq(w, &n.parents, put_cid);
    put_seq(w, &n.changes, put_change);
    w.str(&n.author).str(&n.message).i64(n.timestamp_secs);
}

fn get_new_changeset(r: &mut Reader<'_>) -> R<NewChangeset> {
    Ok(NewChangeset {
        parents: get_seq(r, 32, get_cid)?,
        changes: get_seq(r, 3, get_change)?,
        author: r.str()?.to_owned(),
        message: r.str()?.to_owned(),
        timestamp_secs: r.i64()?,
    })
}

fn put_created(w: &mut Writer, c: &CreatedChangeset) {
    put_cid(w, &c.id);
    w.varint(c.seq);
    put_bool(w, c.is_new);
}

fn get_created(r: &mut Reader<'_>) -> R<CreatedChangeset> {
    Ok(CreatedChangeset {
        id: get_cid(r)?,
        seq: r.varint()?,
        is_new: get_bool(r)?,
    })
}

fn put_merge_entry(w: &mut Writer, e: &MergeEntry) {
    match e {
        MergeEntry::File(f) => {
            w.u8(0);
            put_file_entry(w, f);
        }
        MergeEntry::Dir(tree) => {
            w.u8(1);
            put_tid(w, tree);
        }
    }
}

fn get_merge_entry(r: &mut Reader<'_>) -> R<MergeEntry> {
    match r.u8()? {
        0 => Ok(MergeEntry::File(get_file_entry(r)?)),
        1 => Ok(MergeEntry::Dir(get_tid(r)?)),
        tag => Err(DecodeError::UnknownTag {
            field: "merge entry",
            tag,
        }),
    }
}

fn put_conflict(w: &mut Writer, c: &Conflict) {
    w.str(c.path.as_str());
    put_opt(w, &c.base, put_merge_entry);
    put_opt(w, &c.ours, put_merge_entry);
    put_opt(w, &c.theirs, put_merge_entry);
}

fn get_conflict(r: &mut Reader<'_>) -> R<Conflict> {
    Ok(Conflict {
        path: get_path(r)?,
        base: get_opt(r, get_merge_entry)?,
        ours: get_opt(r, get_merge_entry)?,
        theirs: get_opt(r, get_merge_entry)?,
    })
}

fn put_conflicts(w: &mut Writer, conflicts: &[Conflict]) {
    put_seq(w, conflicts, put_conflict);
}

fn get_conflicts(r: &mut Reader<'_>) -> R<Vec<Conflict>> {
    get_seq(r, 4, get_conflict)
}

fn put_ref_update(w: &mut Writer, u: &RefUpdate) {
    w.varint(u.seq);
    put_ref_name(w, &u.name);
    put_opt(w, &u.old, put_cid);
    put_opt(w, &u.new, put_cid);
}

fn get_ref_update(r: &mut Reader<'_>) -> R<RefUpdate> {
    Ok(RefUpdate {
        seq: r.varint()?,
        name: get_ref_name(r)?,
        old: get_opt(r, get_cid)?,
        new: get_opt(r, get_cid)?,
    })
}

fn put_ref_move(w: &mut Writer, m: &RefMove) {
    match m {
        RefMove::Moved { seq } => {
            w.u8(0).varint(*seq);
        }
        RefMove::Unchanged => {
            w.u8(1);
        }
        RefMove::Mismatch { current } => {
            w.u8(2);
            put_opt(w, current, put_cid);
        }
    }
}

fn get_ref_move(r: &mut Reader<'_>) -> R<RefMove> {
    match r.u8()? {
        0 => Ok(RefMove::Moved { seq: r.varint()? }),
        1 => Ok(RefMove::Unchanged),
        2 => Ok(RefMove::Mismatch {
            current: get_opt(r, get_cid)?,
        }),
        tag => Err(DecodeError::UnknownTag {
            field: "ref move",
            tag,
        }),
    }
}

fn put_land(w: &mut Writer, o: &LandOutcome) {
    match o {
        LandOutcome::Landed {
            tip,
            rebased,
            attempts,
        } => {
            w.u8(0);
            put_cid(w, tip);
            w.varint(*rebased as u64).varint(u64::from(*attempts));
        }
        LandOutcome::AlreadyLanded { head } => {
            w.u8(1);
            put_cid(w, head);
        }
        LandOutcome::Conflicts { at, conflicts } => {
            w.u8(2);
            put_cid(w, at);
            put_conflicts(w, conflicts);
        }
        LandOutcome::Contended { attempts } => {
            w.u8(3).varint(u64::from(*attempts));
        }
    }
}

fn get_land(r: &mut Reader<'_>) -> R<LandOutcome> {
    match r.u8()? {
        0 => Ok(LandOutcome::Landed {
            tip: get_cid(r)?,
            rebased: usize::try_from(r.varint()?).map_err(|_| bad("rebased count"))?,
            attempts: u32::try_from(r.varint()?).map_err(|_| bad("attempt count"))?,
        }),
        1 => Ok(LandOutcome::AlreadyLanded { head: get_cid(r)? }),
        2 => Ok(LandOutcome::Conflicts {
            at: get_cid(r)?,
            conflicts: get_conflicts(r)?,
        }),
        3 => Ok(LandOutcome::Contended {
            attempts: u32::try_from(r.varint()?).map_err(|_| bad("attempt count"))?,
        }),
        tag => Err(DecodeError::UnknownTag {
            field: "land outcome",
            tag,
        }),
    }
}

fn put_merge_outcome(w: &mut Writer, o: &MergeOutcome) {
    match o {
        MergeOutcome::UpToDate => {
            w.u8(0);
        }
        MergeOutcome::FastForward(id) => {
            w.u8(1);
            put_cid(w, id);
        }
        MergeOutcome::Merged(created) => {
            w.u8(2);
            put_created(w, created);
        }
        MergeOutcome::Conflicts(c) => {
            w.u8(3);
            put_conflicts(w, c);
        }
    }
}

fn get_merge_outcome(r: &mut Reader<'_>) -> R<MergeOutcome> {
    match r.u8()? {
        0 => Ok(MergeOutcome::UpToDate),
        1 => Ok(MergeOutcome::FastForward(get_cid(r)?)),
        2 => Ok(MergeOutcome::Merged(get_created(r)?)),
        3 => Ok(MergeOutcome::Conflicts(get_conflicts(r)?)),
        tag => Err(DecodeError::UnknownTag {
            field: "merge outcome",
            tag,
        }),
    }
}

fn put_rebase(w: &mut Writer, o: &RebaseOutcome) {
    match o {
        RebaseOutcome::AlreadyBased => {
            w.u8(0);
        }
        RebaseOutcome::AlreadyApplied => {
            w.u8(1);
        }
        RebaseOutcome::Rebased(created) => {
            w.u8(2);
            put_created(w, created);
        }
        RebaseOutcome::Conflicts(c) => {
            w.u8(3);
            put_conflicts(w, c);
        }
    }
}

fn get_rebase(r: &mut Reader<'_>) -> R<RebaseOutcome> {
    match r.u8()? {
        0 => Ok(RebaseOutcome::AlreadyBased),
        1 => Ok(RebaseOutcome::AlreadyApplied),
        2 => Ok(RebaseOutcome::Rebased(get_created(r)?)),
        3 => Ok(RebaseOutcome::Conflicts(get_conflicts(r)?)),
        tag => Err(DecodeError::UnknownTag {
            field: "rebase outcome",
            tag,
        }),
    }
}

fn put_stack(w: &mut Writer, o: &StackRebase) {
    match o {
        StackRebase::AlreadyIncluded => {
            w.u8(0);
        }
        StackRebase::NothingToApply => {
            w.u8(1);
        }
        StackRebase::Rebased { tip, rebased } => {
            w.u8(2);
            put_cid(w, tip);
            w.varint(*rebased as u64);
        }
        StackRebase::Conflicts { at, conflicts } => {
            w.u8(3);
            put_cid(w, at);
            put_conflicts(w, conflicts);
        }
    }
}

fn get_stack(r: &mut Reader<'_>) -> R<StackRebase> {
    match r.u8()? {
        0 => Ok(StackRebase::AlreadyIncluded),
        1 => Ok(StackRebase::NothingToApply),
        2 => Ok(StackRebase::Rebased {
            tip: get_cid(r)?,
            rebased: usize::try_from(r.varint()?).map_err(|_| bad("rebased count"))?,
        }),
        3 => Ok(StackRebase::Conflicts {
            at: get_cid(r)?,
            conflicts: get_conflicts(r)?,
        }),
        tag => Err(DecodeError::UnknownTag {
            field: "stack rebase",
            tag,
        }),
    }
}

fn put_revert(w: &mut Writer, o: &RevertOutcome) {
    match o {
        RevertOutcome::Reverted(created) => {
            w.u8(0);
            put_created(w, created);
        }
        RevertOutcome::NothingToRevert => {
            w.u8(1);
        }
        RevertOutcome::Conflicts(c) => {
            w.u8(2);
            put_conflicts(w, c);
        }
    }
}

fn get_revert(r: &mut Reader<'_>) -> R<RevertOutcome> {
    match r.u8()? {
        0 => Ok(RevertOutcome::Reverted(get_created(r)?)),
        1 => Ok(RevertOutcome::NothingToRevert),
        2 => Ok(RevertOutcome::Conflicts(get_conflicts(r)?)),
        tag => Err(DecodeError::UnknownTag {
            field: "revert outcome",
            tag,
        }),
    }
}

fn put_diff_entry(w: &mut Writer, e: &DiffEntry) {
    match e {
        DiffEntry::Added { path, new } => {
            w.u8(0).str(path.as_str());
            put_file_entry(w, new);
        }
        DiffEntry::Removed { path, old } => {
            w.u8(1).str(path.as_str());
            put_file_entry(w, old);
        }
        DiffEntry::Modified { path, old, new } => {
            w.u8(2).str(path.as_str());
            put_file_entry(w, old);
            put_file_entry(w, new);
        }
    }
}

fn get_diff_entry(r: &mut Reader<'_>) -> R<DiffEntry> {
    match r.u8()? {
        0 => Ok(DiffEntry::Added {
            path: get_path(r)?,
            new: get_file_entry(r)?,
        }),
        1 => Ok(DiffEntry::Removed {
            path: get_path(r)?,
            old: get_file_entry(r)?,
        }),
        2 => Ok(DiffEntry::Modified {
            path: get_path(r)?,
            old: get_file_entry(r)?,
            new: get_file_entry(r)?,
        }),
        tag => Err(DecodeError::UnknownTag {
            field: "diff entry",
            tag,
        }),
    }
}

fn put_history_mode(w: &mut Writer, m: HistoryMode) {
    w.u8(match m {
        HistoryMode::FirstParent => 0,
        HistoryMode::All => 1,
    });
}

fn get_history_mode(r: &mut Reader<'_>) -> R<HistoryMode> {
    match r.u8()? {
        0 => Ok(HistoryMode::FirstParent),
        1 => Ok(HistoryMode::All),
        tag => Err(DecodeError::UnknownTag {
            field: "history mode",
            tag,
        }),
    }
}

fn put_move_mode(w: &mut Writer, m: MoveMode) {
    w.u8(match m {
        MoveMode::FastForwardOnly => 0,
        MoveMode::Force => 1,
    });
}

fn get_move_mode(r: &mut Reader<'_>) -> R<MoveMode> {
    match r.u8()? {
        0 => Ok(MoveMode::FastForwardOnly),
        1 => Ok(MoveMode::Force),
        tag => Err(DecodeError::UnknownTag {
            field: "move mode",
            tag,
        }),
    }
}

fn put_cursor(w: &mut Writer, c: &HistoryCursor) {
    w.bytes(&c.to_bytes());
}

fn get_cursor(r: &mut Reader<'_>) -> R<HistoryCursor> {
    HistoryCursor::from_bytes(r.bytes()?).map_err(|_| bad("history cursor"))
}

fn put_history_page(w: &mut Writer, p: &HistoryPage) {
    put_seq(w, &p.entries, |w, e| {
        put_cid(w, &e.id);
        put_changeset(w, &e.changeset);
    });
    put_opt(w, &p.next, put_cursor);
}

fn get_history_page(r: &mut Reader<'_>) -> R<HistoryPage> {
    Ok(HistoryPage {
        entries: get_seq(r, 33, |r| {
            Ok(HistoryEntry {
                id: get_cid(r)?,
                changeset: get_changeset(r)?,
            })
        })?,
        next: get_opt(r, get_cursor)?,
    })
}

fn put_unlanded(w: &mut Writer, p: &UnlandedPage) {
    put_seq(w, &p.entries, |w, e| {
        w.varint(e.seq);
        put_cid(w, &e.id);
    });
    w.varint(p.scanned_to);
    put_bool(w, p.complete);
}

fn get_unlanded(r: &mut Reader<'_>) -> R<UnlandedPage> {
    Ok(UnlandedPage {
        entries: get_seq(r, 33, |r| {
            Ok(LogEntry {
                seq: r.varint()?,
                id: get_cid(r)?,
            })
        })?,
        scanned_to: r.varint()?,
        complete: get_bool(r)?,
    })
}

fn put_merge_request(w: &mut Writer, m: &MergeRequest) {
    put_cid(w, &m.ours);
    put_cid(w, &m.theirs);
    w.str(&m.author).str(&m.message).i64(m.timestamp_secs);
}

fn get_merge_request(r: &mut Reader<'_>) -> R<MergeRequest> {
    Ok(MergeRequest {
        ours: get_cid(r)?,
        theirs: get_cid(r)?,
        author: r.str()?.to_owned(),
        message: r.str()?.to_owned(),
        timestamp_secs: r.i64()?,
    })
}

fn put_revert_request(w: &mut Writer, m: &RevertRequest) {
    put_cid(w, &m.target);
    put_cid(w, &m.onto);
    w.str(&m.author).str(&m.message).i64(m.timestamp_secs);
}

fn get_revert_request(r: &mut Reader<'_>) -> R<RevertRequest> {
    Ok(RevertRequest {
        target: get_cid(r)?,
        onto: get_cid(r)?,
        author: r.str()?.to_owned(),
        message: r.str()?.to_owned(),
        timestamp_secs: r.i64()?,
    })
}

fn put_path_cursor(w: &mut Writer, c: &PathHistoryCursor) {
    w.bytes(&c.to_bytes());
}

fn get_path_cursor(r: &mut Reader<'_>) -> R<PathHistoryCursor> {
    PathHistoryCursor::from_bytes(r.bytes()?).map_err(|_| bad("path history cursor"))
}

fn put_search_cursor(w: &mut Writer, c: &SearchCursor) {
    w.bytes(&c.to_bytes());
}

fn get_search_cursor(r: &mut Reader<'_>) -> R<SearchCursor> {
    SearchCursor::from_bytes(r.bytes()?).map_err(|_| bad("search cursor"))
}

fn put_file_blame(w: &mut Writer, blame: &FileBlame) {
    match blame {
        FileBlame::Lines(runs) => {
            w.u8(0);
            put_seq(w, runs, |w, run| {
                put_cid(w, &run.origin);
                w.varint(u64::from(run.origin_line))
                    .varint(u64::from(run.len));
            });
        }
        FileBlame::TooLarge => {
            w.u8(1);
        }
        FileBlame::Binary => {
            w.u8(2);
        }
    }
}

fn get_file_blame(r: &mut Reader<'_>) -> R<FileBlame> {
    match r.u8()? {
        0 => {
            let line =
                |r: &mut Reader<'_>| u32::try_from(r.varint()?).map_err(|_| bad("line number"));
            Ok(FileBlame::Lines(get_seq(r, 34, |r| {
                Ok(Run {
                    origin: get_cid(r)?,
                    origin_line: line(r)?,
                    len: line(r)?,
                })
            })?))
        }
        1 => Ok(FileBlame::TooLarge),
        2 => Ok(FileBlame::Binary),
        tag => Err(DecodeError::UnknownTag {
            field: "blame",
            tag,
        }),
    }
}

fn put_copy(w: &mut Writer, c: &CopyRecord) {
    w.str(c.destination.as_str())
        .str(c.source.as_str())
        .u8(match c.kind {
            CopyKind::Rename => 0,
            CopyKind::Copy => 1,
        });
    w.u8(c.similarity);
}

fn get_copy(r: &mut Reader<'_>) -> R<CopyRecord> {
    let destination = get_path(r)?;
    let source = get_path(r)?;
    let kind = match r.u8()? {
        0 => CopyKind::Rename,
        1 => CopyKind::Copy,
        tag => {
            return Err(DecodeError::UnknownTag {
                field: "copy kind",
                tag,
            });
        }
    };
    let similarity = r.u8()?;
    if similarity > 100 {
        return Err(bad("similarity"));
    }
    Ok(CopyRecord {
        destination,
        source,
        kind,
        similarity,
    })
}

fn put_path_history_page(w: &mut Writer, p: &PathHistoryPage) {
    put_seq(w, &p.entries, |w, e| {
        put_cid(w, &e.id);
        put_changeset(w, &e.changeset);
    });
    put_opt(w, &p.next, put_path_cursor);
    w.varint(p.scanned);
}

fn get_path_history_page(r: &mut Reader<'_>) -> R<PathHistoryPage> {
    Ok(PathHistoryPage {
        entries: get_seq(r, 33, |r| {
            Ok(PathHistoryEntry {
                id: get_cid(r)?,
                changeset: get_changeset(r)?,
            })
        })?,
        next: get_opt(r, get_path_cursor)?,
        scanned: r.varint()?,
    })
}

fn put_search_page(w: &mut Writer, p: &SearchPage) {
    put_seq(w, &p.files, |w, (path, entry)| {
        w.str(path.as_str());
        put_file_entry(w, entry);
    });
    put_opt(w, &p.next, put_search_cursor);
    w.varint(p.scanned);
}

fn get_search_page(r: &mut Reader<'_>) -> R<SearchPage> {
    Ok(SearchPage {
        files: get_seq(r, 35, |r| Ok((get_path(r)?, get_file_entry(r)?)))?,
        next: get_opt(r, get_search_cursor)?,
        scanned: r.varint()?,
    })
}

// ---------------------------------------------------------------------------
// Requests

impl Request {
    /// The operation number this request is sent with.
    pub fn opcode(&self) -> u8 {
        match self {
            Self::Ping => 0,
            Self::GetChangeset { .. } => 1,
            Self::GetRootTree { .. } => 2,
            Self::GetTree { .. } => 3,
            Self::GetBlob { .. } => 4,
            Self::UploadBlob { .. } => 5,
            Self::MissingBlobs { .. } => 6,
            Self::CreateChangeset { .. } => 7,
            Self::GetRef { .. } => 8,
            Self::ListRefs { .. } => 9,
            Self::MoveRef { .. } => 10,
            Self::DeleteRef { .. } => 11,
            Self::RefUpdates { .. } => 12,
            Self::Land { .. } => 13,
            Self::Merge { .. } => 14,
            Self::Rebase { .. } => 15,
            Self::RebaseStack { .. } => 16,
            Self::Revert { .. } => 17,
            Self::History { .. } => 18,
            Self::DiffChangesets { .. } => 19,
            Self::DiffAgainstMergeBase { .. } => 20,
            Self::MergeBases { .. } => 21,
            Self::IsAncestor { .. } => 22,
            Self::IsLanded { .. } => 23,
            Self::ListUnlanded { .. } => 24,
            Self::PathHistory { .. } => 25,
            Self::Blame { .. } => 26,
            Self::CopiesIn { .. } => 27,
            Self::SearchPaths { .. } => 28,
            Self::UploadBlobs { .. } => 29,
            Self::ChangesetsForGit { .. } => 30,
            Self::GitForChangesets { .. } => 31,
            Self::RecordGitCommits { .. } => 32,
            Self::CanReadAll { .. } => 33,
        }
    }

    /// The request as a frame payload: its number, the operation, then its
    /// fields.
    pub fn encode(&self, request_id: u64) -> Vec<u8> {
        let mut w = Writer::default();
        w.varint(request_id).u8(self.opcode());
        match self {
            Self::Ping => {}
            Self::GetChangeset { repo, id } => {
                put_repo(&mut w, repo);
                put_cid(&mut w, id);
            }
            Self::GetRootTree { repo, changeset } => {
                put_repo(&mut w, repo);
                put_cid(&mut w, changeset);
            }
            Self::GetTree { repo, id } => {
                put_repo(&mut w, repo);
                put_tid(&mut w, id);
            }
            Self::GetBlob { repo, id } => {
                put_repo(&mut w, repo);
                put_bid(&mut w, id);
            }
            Self::UploadBlob { repo, id, frame } => {
                put_repo(&mut w, repo);
                put_bid(&mut w, id);
                w.bytes(frame);
            }
            Self::UploadBlobs { repo, blobs } => {
                put_repo(&mut w, repo);
                put_seq(&mut w, blobs, |w, (id, frame)| {
                    put_bid(w, id);
                    w.bytes(frame);
                });
            }
            Self::ChangesetsForGit { repo, oids } => {
                put_repo(&mut w, repo);
                put_seq(&mut w, oids, put_git_oid);
            }
            Self::GitForChangesets { repo, changesets } => {
                put_repo(&mut w, repo);
                put_seq(&mut w, changesets, put_cid);
            }
            Self::RecordGitCommits { repo, entries } => {
                put_repo(&mut w, repo);
                put_seq(&mut w, entries, |w, (oid, changeset)| {
                    put_git_oid(w, oid);
                    put_cid(w, changeset);
                });
            }
            Self::CanReadAll { repo } => put_repo(&mut w, repo),
            Self::MissingBlobs { repo, ids } => {
                put_repo(&mut w, repo);
                put_seq(&mut w, ids, put_bid);
            }
            Self::CreateChangeset { repo, new } => {
                put_repo(&mut w, repo);
                put_new_changeset(&mut w, new);
            }
            Self::GetRef { repo, name } => {
                put_repo(&mut w, repo);
                put_ref_name(&mut w, name);
            }
            Self::ListRefs { repo } => put_repo(&mut w, repo),
            Self::MoveRef {
                repo,
                name,
                expected,
                new,
                mode,
            } => {
                put_repo(&mut w, repo);
                put_ref_name(&mut w, name);
                put_opt(&mut w, expected, put_cid);
                put_cid(&mut w, new);
                put_move_mode(&mut w, *mode);
            }
            Self::DeleteRef {
                repo,
                name,
                expected,
            } => {
                put_repo(&mut w, repo);
                put_ref_name(&mut w, name);
                put_cid(&mut w, expected);
            }
            Self::RefUpdates {
                repo,
                after_seq,
                limit,
                wait_millis,
            } => {
                put_repo(&mut w, repo);
                w.varint(*after_seq).varint(*limit).varint(*wait_millis);
            }
            Self::Land { repo, tip, target } => {
                put_repo(&mut w, repo);
                put_cid(&mut w, tip);
                put_ref_name(&mut w, target);
            }
            Self::Merge { repo, request } => {
                put_repo(&mut w, repo);
                put_merge_request(&mut w, request);
            }
            Self::Rebase { repo, id, onto } => {
                put_repo(&mut w, repo);
                put_cid(&mut w, id);
                put_cid(&mut w, onto);
            }
            Self::RebaseStack { repo, tip, onto } => {
                put_repo(&mut w, repo);
                put_cid(&mut w, tip);
                put_cid(&mut w, onto);
            }
            Self::Revert { repo, request } => {
                put_repo(&mut w, repo);
                put_revert_request(&mut w, request);
            }
            Self::History {
                repo,
                start,
                mode,
                cursor,
                limit,
            } => {
                put_repo(&mut w, repo);
                put_cid(&mut w, start);
                put_history_mode(&mut w, *mode);
                put_opt(&mut w, cursor, put_cursor);
                w.varint(*limit);
            }
            Self::DiffChangesets { repo, from, to } => {
                put_repo(&mut w, repo);
                put_cid(&mut w, from);
                put_cid(&mut w, to);
            }
            Self::DiffAgainstMergeBase { repo, target, tip } => {
                put_repo(&mut w, repo);
                put_cid(&mut w, target);
                put_cid(&mut w, tip);
            }
            Self::MergeBases { repo, a, b } => {
                put_repo(&mut w, repo);
                put_cid(&mut w, a);
                put_cid(&mut w, b);
            }
            Self::IsAncestor {
                repo,
                ancestor,
                descendant,
            } => {
                put_repo(&mut w, repo);
                put_cid(&mut w, ancestor);
                put_cid(&mut w, descendant);
            }
            Self::IsLanded { repo, id } => {
                put_repo(&mut w, repo);
                put_cid(&mut w, id);
            }
            Self::ListUnlanded {
                repo,
                after_seq,
                limit,
            } => {
                put_repo(&mut w, repo);
                w.varint(*after_seq).varint(*limit);
            }
            Self::PathHistory {
                repo,
                start,
                path,
                cursor,
                limit,
            } => {
                put_repo(&mut w, repo);
                put_cid(&mut w, start);
                w.str(path.as_str());
                put_opt(&mut w, cursor, put_path_cursor);
                w.varint(*limit);
            }
            Self::Blame {
                repo,
                changeset,
                path,
            } => {
                put_repo(&mut w, repo);
                put_cid(&mut w, changeset);
                w.str(path.as_str());
            }
            Self::CopiesIn { repo, changeset } => {
                put_repo(&mut w, repo);
                put_cid(&mut w, changeset);
            }
            Self::SearchPaths {
                repo,
                changeset,
                pattern,
                case_insensitive,
                cursor,
                limit,
            } => {
                put_repo(&mut w, repo);
                put_cid(&mut w, changeset);
                w.str(pattern);
                put_bool(&mut w, *case_insensitive);
                put_opt(&mut w, cursor, put_search_cursor);
                w.varint(*limit);
            }
        }
        w.finish()
    }

    /// Decode a frame payload into the request number and the request.
    pub fn decode(payload: &[u8]) -> R<(u64, Request)> {
        let mut r = Reader::new(payload);
        let request_id = r.varint()?;
        let opcode = r.u8()?;
        let request = match opcode {
            0 => Self::Ping,
            1 => Self::GetChangeset {
                repo: get_repo(&mut r)?,
                id: get_cid(&mut r)?,
            },
            2 => Self::GetRootTree {
                repo: get_repo(&mut r)?,
                changeset: get_cid(&mut r)?,
            },
            3 => Self::GetTree {
                repo: get_repo(&mut r)?,
                id: get_tid(&mut r)?,
            },
            4 => Self::GetBlob {
                repo: get_repo(&mut r)?,
                id: get_bid(&mut r)?,
            },
            5 => Self::UploadBlob {
                repo: get_repo(&mut r)?,
                id: get_bid(&mut r)?,
                frame: r.bytes()?.to_vec(),
            },
            29 => Self::UploadBlobs {
                repo: get_repo(&mut r)?,
                // An ID and an (at least one byte long) length-prefixed frame.
                blobs: get_seq(&mut r, 34, |r| Ok((get_bid(r)?, r.bytes()?.to_vec())))?,
            },
            30 => Self::ChangesetsForGit {
                repo: get_repo(&mut r)?,
                // A length-prefixed 20- or 32-byte object ID.
                oids: get_seq(&mut r, 21, get_git_oid)?,
            },
            31 => Self::GitForChangesets {
                repo: get_repo(&mut r)?,
                changesets: get_seq(&mut r, 32, get_cid)?,
            },
            32 => Self::RecordGitCommits {
                repo: get_repo(&mut r)?,
                entries: get_seq(&mut r, 52, |r| Ok((get_git_oid(r)?, get_cid(r)?)))?,
            },
            33 => Self::CanReadAll {
                repo: get_repo(&mut r)?,
            },
            6 => Self::MissingBlobs {
                repo: get_repo(&mut r)?,
                ids: get_seq(&mut r, 32, get_bid)?,
            },
            7 => Self::CreateChangeset {
                repo: get_repo(&mut r)?,
                new: get_new_changeset(&mut r)?,
            },
            8 => Self::GetRef {
                repo: get_repo(&mut r)?,
                name: get_ref_name(&mut r)?,
            },
            9 => Self::ListRefs {
                repo: get_repo(&mut r)?,
            },
            10 => Self::MoveRef {
                repo: get_repo(&mut r)?,
                name: get_ref_name(&mut r)?,
                expected: get_opt(&mut r, get_cid)?,
                new: get_cid(&mut r)?,
                mode: get_move_mode(&mut r)?,
            },
            11 => Self::DeleteRef {
                repo: get_repo(&mut r)?,
                name: get_ref_name(&mut r)?,
                expected: get_cid(&mut r)?,
            },
            12 => Self::RefUpdates {
                repo: get_repo(&mut r)?,
                after_seq: r.varint()?,
                limit: r.varint()?,
                wait_millis: r.varint()?,
            },
            13 => Self::Land {
                repo: get_repo(&mut r)?,
                tip: get_cid(&mut r)?,
                target: get_ref_name(&mut r)?,
            },
            14 => Self::Merge {
                repo: get_repo(&mut r)?,
                request: get_merge_request(&mut r)?,
            },
            15 => Self::Rebase {
                repo: get_repo(&mut r)?,
                id: get_cid(&mut r)?,
                onto: get_cid(&mut r)?,
            },
            16 => Self::RebaseStack {
                repo: get_repo(&mut r)?,
                tip: get_cid(&mut r)?,
                onto: get_cid(&mut r)?,
            },
            17 => Self::Revert {
                repo: get_repo(&mut r)?,
                request: get_revert_request(&mut r)?,
            },
            18 => Self::History {
                repo: get_repo(&mut r)?,
                start: get_cid(&mut r)?,
                mode: get_history_mode(&mut r)?,
                cursor: get_opt(&mut r, get_cursor)?,
                limit: r.varint()?,
            },
            19 => Self::DiffChangesets {
                repo: get_repo(&mut r)?,
                from: get_cid(&mut r)?,
                to: get_cid(&mut r)?,
            },
            20 => Self::DiffAgainstMergeBase {
                repo: get_repo(&mut r)?,
                target: get_cid(&mut r)?,
                tip: get_cid(&mut r)?,
            },
            21 => Self::MergeBases {
                repo: get_repo(&mut r)?,
                a: get_cid(&mut r)?,
                b: get_cid(&mut r)?,
            },
            22 => Self::IsAncestor {
                repo: get_repo(&mut r)?,
                ancestor: get_cid(&mut r)?,
                descendant: get_cid(&mut r)?,
            },
            23 => Self::IsLanded {
                repo: get_repo(&mut r)?,
                id: get_cid(&mut r)?,
            },
            24 => Self::ListUnlanded {
                repo: get_repo(&mut r)?,
                after_seq: r.varint()?,
                limit: r.varint()?,
            },
            25 => Self::PathHistory {
                repo: get_repo(&mut r)?,
                start: get_cid(&mut r)?,
                path: get_path(&mut r)?,
                cursor: get_opt(&mut r, get_path_cursor)?,
                limit: r.varint()?,
            },
            26 => Self::Blame {
                repo: get_repo(&mut r)?,
                changeset: get_cid(&mut r)?,
                path: get_path(&mut r)?,
            },
            27 => Self::CopiesIn {
                repo: get_repo(&mut r)?,
                changeset: get_cid(&mut r)?,
            },
            28 => Self::SearchPaths {
                repo: get_repo(&mut r)?,
                changeset: get_cid(&mut r)?,
                pattern: r.str()?.to_owned(),
                case_insensitive: get_bool(&mut r)?,
                cursor: get_opt(&mut r, get_search_cursor)?,
                limit: r.varint()?,
            },
            tag => {
                return Err(DecodeError::UnknownTag {
                    field: "operation",
                    tag,
                });
            }
        };
        r.finish()?;
        Ok((request_id, request))
    }
}

// ---------------------------------------------------------------------------
// Replies

impl Response {
    /// The kind number this answer is sent with. For most answers it equals
    /// the operation number of the request it answers. The exceptions are
    /// `RefMove`, which answers both `MoveRef` (10) and `DeleteRef` (11) and
    /// is sent as 10; `Bool`, which answers `IsAncestor` (22), `IsLanded`
    /// (23) and `CanReadAll` (33) and is sent as 22; and `Uploaded`, which
    /// answers `UploadBlob` (11) and `UploadBlobs` (29) and is sent as 5.
    pub fn kind(&self) -> u8 {
        match self {
            Self::Pong => 0,
            Self::Changeset(_) => 1,
            Self::RootTree(_) => 2,
            Self::Tree(_) => 3,
            Self::Blob(_) => 4,
            Self::Uploaded => 5,
            Self::Missing(_) => 6,
            Self::Created(_) => 7,
            Self::Ref(_) => 8,
            Self::Refs(_) => 9,
            Self::RefMove(_) => 10,
            Self::RefUpdates(_) => 12,
            Self::Land(_) => 13,
            Self::Merge(_) => 14,
            Self::Rebase(_) => 15,
            Self::RebaseStack(_) => 16,
            Self::Revert(_) => 17,
            Self::History(_) => 18,
            Self::Diff(_) => 19,
            Self::MergeBaseDiff(_) => 20,
            Self::Bases(_) => 21,
            Self::Bool(_) => 22,
            Self::Unlanded(_) => 24,
            Self::PathHistory(_) => 25,
            Self::Blame(_) => 26,
            Self::Copies(_) => 27,
            Self::Search(_) => 28,
            Self::ChangesetsForGit(_) => 30,
            Self::GitForChangesets(_) => 31,
            Self::GitCommitsRecorded(_) => 32,
        }
    }
}

const STATUS_OK: u8 = 0;
const STATUS_ERR: u8 = 1;

/// Encode the answer to request `request_id` as a frame payload.
pub fn encode_reply(request_id: u64, reply: &Reply) -> Vec<u8> {
    let mut w = Writer::default();
    w.varint(request_id);
    match reply {
        Err(err) => {
            w.u8(STATUS_ERR);
            put_wire_error(&mut w, err);
        }
        Ok(response) => {
            w.u8(STATUS_OK).u8(response.kind());
            put_response(&mut w, response);
        }
    }
    w.finish()
}

fn put_response(w: &mut Writer, response: &Response) {
    match response {
        Response::Pong | Response::Uploaded => {}
        Response::Changeset(c) => put_opt(w, c, put_changeset),
        Response::RootTree(t) => put_opt(w, t, put_tid),
        Response::Tree(t) => put_opt(w, t, put_tree),
        Response::Blob(frame) => put_opt(w, frame, |w, f| {
            w.bytes(f);
        }),
        Response::Missing(ids) => put_seq(w, ids, put_bid),
        Response::Created(c) => put_created(w, c),
        Response::Ref(id) => put_opt(w, id, put_cid),
        Response::Refs(refs) => put_seq(w, refs, |w, (name, id)| {
            put_ref_name(w, name);
            put_cid(w, id);
        }),
        Response::RefMove(m) => put_ref_move(w, m),
        Response::RefUpdates(updates) => put_seq(w, updates, put_ref_update),
        Response::Land(o) => put_land(w, o),
        Response::Merge(o) => put_merge_outcome(w, o),
        Response::Rebase(o) => put_rebase(w, o),
        Response::RebaseStack(o) => put_stack(w, o),
        Response::Revert(o) => put_revert(w, o),
        Response::History(p) => put_history_page(w, p),
        Response::Diff(entries) => put_seq(w, entries, put_diff_entry),
        Response::MergeBaseDiff(d) => {
            put_opt(w, &d.base, put_cid);
            put_seq(w, &d.entries, put_diff_entry);
        }
        Response::Bases(ids) => put_seq(w, ids, put_cid),
        Response::Bool(b) => put_bool(w, *b),
        Response::Unlanded(p) => put_unlanded(w, p),
        Response::PathHistory(p) => put_path_history_page(w, p),
        Response::Blame(b) => put_opt(w, b, put_file_blame),
        Response::Copies(c) => put_seq(w, c, put_copy),
        Response::Search(p) => put_search_page(w, p),
        Response::ChangesetsForGit(ids) => {
            put_seq(w, ids, |w, id| put_opt(w, id, put_cid));
        }
        Response::GitForChangesets(lists) => {
            put_seq(w, lists, |w, oids| put_seq(w, oids, put_git_oid));
        }
        Response::GitCommitsRecorded(count) => {
            w.varint(*count);
        }
    }
}

/// Decode a reply frame payload into the request number it answers and the
/// answer.
pub fn decode_reply(payload: &[u8]) -> R<(u64, Reply)> {
    let mut r = Reader::new(payload);
    let request_id = r.varint()?;
    let reply = match r.u8()? {
        STATUS_ERR => Err(get_wire_error(&mut r)?),
        STATUS_OK => {
            let kind = r.u8()?;
            Ok(get_response(&mut r, kind)?)
        }
        tag => {
            return Err(DecodeError::UnknownTag {
                field: "reply status",
                tag,
            });
        }
    };
    r.finish()?;
    Ok((request_id, reply))
}

fn get_response(r: &mut Reader<'_>, kind: u8) -> R<Response> {
    Ok(match kind {
        0 => Response::Pong,
        1 => Response::Changeset(get_opt(r, get_changeset)?),
        2 => Response::RootTree(get_opt(r, get_tid)?),
        3 => Response::Tree(get_opt(r, get_tree)?),
        4 => Response::Blob(get_opt(r, |r| Ok(r.bytes()?.to_vec()))?),
        5 => Response::Uploaded,
        6 => Response::Missing(get_seq(r, 32, get_bid)?),
        7 => Response::Created(get_created(r)?),
        8 => Response::Ref(get_opt(r, get_cid)?),
        9 => Response::Refs(get_seq(r, 34, |r| Ok((get_ref_name(r)?, get_cid(r)?)))?),
        10 => Response::RefMove(get_ref_move(r)?),
        12 => Response::RefUpdates(get_seq(r, 4, get_ref_update)?),
        13 => Response::Land(get_land(r)?),
        14 => Response::Merge(get_merge_outcome(r)?),
        15 => Response::Rebase(get_rebase(r)?),
        16 => Response::RebaseStack(get_stack(r)?),
        17 => Response::Revert(get_revert(r)?),
        18 => Response::History(get_history_page(r)?),
        19 => Response::Diff(get_seq(r, 36, get_diff_entry)?),
        20 => Response::MergeBaseDiff(MergeBaseDiff {
            base: get_opt(r, get_cid)?,
            entries: get_seq(r, 36, get_diff_entry)?,
        }),
        21 => Response::Bases(get_seq(r, 32, get_cid)?),
        22 => Response::Bool(get_bool(r)?),
        24 => Response::Unlanded(get_unlanded(r)?),
        25 => Response::PathHistory(get_path_history_page(r)?),
        26 => Response::Blame(get_opt(r, get_file_blame)?),
        27 => Response::Copies(get_seq(r, 6, get_copy)?),
        28 => Response::Search(get_search_page(r)?),
        30 => Response::ChangesetsForGit(get_seq(r, 1, |r| get_opt(r, get_cid))?),
        31 => Response::GitForChangesets(get_seq(r, 1, |r| get_seq(r, 20, get_git_oid))?),
        32 => Response::GitCommitsRecorded(r.varint()?),
        tag => {
            return Err(DecodeError::UnknownTag {
                field: "response",
                tag,
            });
        }
    })
}

fn put_wire_error(w: &mut Writer, e: &WireError) {
    w.u8(e.code.to_u8()).str(&e.message);
    put_opt(w, &e.id, |w, id| {
        w.id(id);
    });
}

fn get_wire_error(r: &mut Reader<'_>) -> R<WireError> {
    Ok(WireError {
        code: ErrorCode::from_u8(r.u8()?),
        message: r.str()?.to_owned(),
        id: get_opt(r, |r| r.id())?,
    })
}

// ---------------------------------------------------------------------------
// Hello

impl ClientHello {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        w.bytes(MAGIC);
        put_seq(&mut w, &self.versions, |w, v| {
            w.varint(u64::from(*v));
        });
        w.str(&self.client).bytes(&self.credentials);
        w.finish()
    }

    pub fn decode(payload: &[u8]) -> R<Self> {
        let mut r = Reader::new(payload);
        if r.bytes()? != MAGIC {
            return Err(bad("hello marker"));
        }
        let versions = get_seq(&mut r, 1, |r| {
            u16::try_from(r.varint()?).map_err(|_| bad("protocol version"))
        })?;
        let hello = Self {
            versions,
            client: r.str()?.to_owned(),
            credentials: r.bytes()?.to_vec(),
        };
        r.finish()?;
        Ok(hello)
    }

    /// The highest version both sides speak, if any.
    pub fn negotiate(&self, supported: &[u16]) -> Option<u16> {
        self.versions
            .iter()
            .copied()
            .filter(|v| supported.contains(v))
            .max()
    }
}

impl ServerHello {
    pub fn encode(&self) -> Vec<u8> {
        let mut w = Writer::default();
        match self {
            Self::Accepted {
                version,
                server,
                max_frame,
            } => {
                w.u8(STATUS_OK)
                    .varint(u64::from(*version))
                    .str(server)
                    .varint(*max_frame);
            }
            Self::Rejected(err) => {
                w.u8(STATUS_ERR);
                put_wire_error(&mut w, err);
            }
        }
        w.finish()
    }

    pub fn decode(payload: &[u8]) -> R<Self> {
        let mut r = Reader::new(payload);
        let hello = match r.u8()? {
            STATUS_OK => Self::Accepted {
                version: u16::try_from(r.varint()?).map_err(|_| bad("protocol version"))?,
                server: r.str()?.to_owned(),
                max_frame: r.varint()?,
            },
            STATUS_ERR => Self::Rejected(get_wire_error(&mut r)?),
            tag => {
                return Err(DecodeError::UnknownTag {
                    field: "hello status",
                    tag,
                });
            }
        };
        r.finish()?;
        Ok(hello)
    }
}
