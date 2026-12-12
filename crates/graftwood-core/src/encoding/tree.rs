//! Encoding of a directory listing.

use graftwood_proto::{EntryKind, ObjectId, RepoPath, TreeEntry};

use crate::{Error, Result};

const TREE: &str = "tree";

fn bad(reason: &'static str) -> Error {
    Error::Malformed { what: TREE, reason }
}

/// The letter that stands for an entry kind in encoded bytes.
pub(crate) fn kind_byte(kind: EntryKind) -> u8 {
    match kind {
        EntryKind::File => b'f',
        EntryKind::Executable => b'x',
        EntryKind::Symlink => b'l',
        EntryKind::Tree => b'd',
    }
}

/// The entry kind a letter stands for.
///
/// # Errors
///
/// Returns [`Error::Malformed`] for any other byte.
pub(crate) fn kind_from_byte(byte: u8) -> Result<EntryKind> {
    match byte {
        b'f' => Ok(EntryKind::File),
        b'x' => Ok(EntryKind::Executable),
        b'l' => Ok(EntryKind::Symlink),
        b'd' => Ok(EntryKind::Tree),
        _ => Err(bad("unknown entry kind")),
    }
}

/// Writes entries as a tree payload, in the order given.
///
/// Each entry becomes its kind letter, its name, a NUL byte, and its id. The
/// caller is responsible for passing valid, unique names in ascending order;
/// nothing is sorted or checked here, but [`decode_tree`] will refuse the
/// result if they are not.
///
/// ```
/// use graftwood_core::{EntryKind, ObjectId, TreeEntry, decode_tree, encode_tree};
///
/// let target = ObjectId::from_bytes([0x5a; 32]);
/// let listing = [
///     TreeEntry::new("run.sh", EntryKind::Executable, target),
///     TreeEntry::new("tool", EntryKind::Symlink, target),
/// ];
/// let bytes = encode_tree(&listing);
/// assert_eq!(bytes[0], b'x');
/// assert_eq!(bytes.len(), 2 * (1 + 1 + 32) + "run.sh".len() + "tool".len());
/// assert_eq!(decode_tree(&bytes).unwrap(), listing);
/// ```
#[must_use]
pub fn encode_tree(entries: &[TreeEntry]) -> Vec<u8> {
    let mut out = Vec::new();
    for entry in entries {
        out.push(kind_byte(entry.kind));
        out.extend_from_slice(entry.name.as_bytes());
        out.push(0);
        out.extend_from_slice(entry.id.as_bytes());
    }
    out
}

/// Reads a tree payload back into its entries.
///
/// Every entry is checked, in this order: its kind letter, that its name is
/// terminated, that the name is UTF-8 and a single valid path component, that
/// it sorts strictly after the entry before it, and that a full id follows.
///
/// # Errors
///
/// Returns [`Error::Malformed`] with `what` set to `tree` when any check
/// fails.
pub fn decode_tree(bytes: &[u8]) -> Result<Vec<TreeEntry>> {
    let mut rest = bytes;
    let mut previous: Option<String> = None;
    std::iter::from_fn(|| {
        if rest.is_empty() {
            return None;
        }
        let step = (|| {
            let (kind, name, tail) = read_head(rest)?;
            if previous.as_deref().is_some_and(|before| before >= name) {
                return Err(bad("entries out of order"));
            }
            let (id, after) = read_id(tail)?;
            Ok((TreeEntry::new(name, kind, id), after))
        })();
        Some(step.map(|(entry, after)| {
            rest = after;
            previous = Some(entry.name.clone());
            entry
        }))
    })
    .collect()
}

/// Reads an entry's kind letter and name from the front of `bytes`, and
/// returns them with what follows the name's terminator.
fn read_head(bytes: &[u8]) -> Result<(EntryKind, &str, &[u8])> {
    let kind = kind_from_byte(bytes[0])?;
    let body = &bytes[1..];
    let end = body
        .iter()
        .position(|&b| b == 0)
        .ok_or_else(|| bad("unterminated name"))?;
    let name = std::str::from_utf8(&body[..end]).map_err(|_| bad("name is not UTF-8"))?;
    if name.contains('/') || RepoPath::new(name).is_err() {
        return Err(bad("invalid entry name"));
    }
    Ok((kind, name, &body[end + 1..]))
}

/// Reads a 32-byte id from the front of `bytes`, and returns it with the rest.
fn read_id(bytes: &[u8]) -> Result<(ObjectId, &[u8])> {
    if bytes.len() < ObjectId::LEN {
        return Err(bad("truncated id"));
    }
    let (raw, rest) = bytes.split_at(ObjectId::LEN);
    let mut id = [0_u8; ObjectId::LEN];
    id.copy_from_slice(raw);
    Ok((ObjectId::from_bytes(id), rest))
}
