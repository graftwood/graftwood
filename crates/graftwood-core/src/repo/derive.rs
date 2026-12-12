//! Computing a new root tree from a base tree and a list of changes.
//!
//! The changed paths are applied to an in-memory sketch of the directories
//! they pass through. A directory is only read from the object store when a
//! change goes through it, so the work follows the number and depth of the
//! changes and not the size of the repository.

use std::collections::BTreeMap;

use graftwood_proto::{Change, EntryKind, ObjectId, ObjectKind, TreeEntry};

use crate::store::ObjectStore;
use crate::{Error, Result, decode_tree, encode_tree, object_id};

/// A new root tree, and every tree that had to be made to build it.
#[derive(Debug)]
pub(super) struct Derived {
    /// The id of the new root tree.
    pub(super) root: ObjectId,
    /// Each new tree as `(id, payload)`, children before their parent and
    /// siblings by ascending name, so the root comes last.
    pub(super) trees: Vec<(ObjectId, Vec<u8>)>,
}

/// One name inside a directory being edited.
enum Slot {
    /// An entry exactly as stored. When its kind is `Tree` it is a directory
    /// that has not been read.
    Stored(EntryKind, ObjectId),
    /// A directory that was read, or created, and may have been edited.
    Open(Dir),
}

/// A directory being edited, keyed by entry name.
#[derive(Default)]
struct Dir {
    slots: BTreeMap<String, Slot>,
}

/// Why a change cannot be applied, and where.
struct Refusal<'a> {
    path: &'a str,
}

impl Refusal<'_> {
    fn because(&self, rule: &'static str) -> Error {
        Error::InvalidChange {
            path: self.path.to_owned(),
            rule,
        }
    }
}

impl Dir {
    fn read(objects: &dyn ObjectStore, id: ObjectId) -> Result<Self> {
        let slots = decode_tree(&objects.get(id)?)?
            .into_iter()
            .map(|entry| (entry.name, Slot::Stored(entry.kind, entry.id)))
            .collect();
        Ok(Self { slots })
    }

    /// Makes sure `name`, if it is a stored directory, has been read.
    fn open(&mut self, objects: &dyn ObjectStore, name: &str) -> Result<()> {
        if let Some(&Slot::Stored(EntryKind::Tree, id)) = self.slots.get(name) {
            self.slots
                .insert(name.to_owned(), Slot::Open(Dir::read(objects, id)?));
        }
        Ok(())
    }

    fn remove(
        &mut self,
        objects: &dyn ObjectStore,
        names: &[&str],
        refusal: &Refusal<'_>,
    ) -> Result<()> {
        let Some((&name, below)) = names.split_first() else {
            return Err(refusal.because("empty path"));
        };
        if below.is_empty() {
            return match self.slots.get(name) {
                None => Err(refusal.because("deletes a missing file")),
                Some(Slot::Open(_) | Slot::Stored(EntryKind::Tree, _)) => {
                    Err(refusal.because("deletes a directory"))
                }
                Some(Slot::Stored(..)) => {
                    self.slots.remove(name);
                    Ok(())
                }
            };
        }
        self.open(objects, name)?;
        let Some(Slot::Open(child)) = self.slots.get_mut(name) else {
            return Err(refusal.because("deletes a missing file"));
        };
        child.remove(objects, below, refusal)?;
        if child.slots.is_empty() {
            self.slots.remove(name);
        }
        Ok(())
    }

    fn put(
        &mut self,
        objects: &dyn ObjectStore,
        names: &[&str],
        file: (EntryKind, ObjectId),
        refusal: &Refusal<'_>,
    ) -> Result<()> {
        let Some((&name, below)) = names.split_first() else {
            return Err(refusal.because("empty path"));
        };
        if below.is_empty() {
            return match self.slots.get(name) {
                Some(Slot::Open(_) | Slot::Stored(EntryKind::Tree, _)) => {
                    Err(refusal.because("path is a directory"))
                }
                Some(&Slot::Stored(kind, blob)) if (kind, blob) == file => {
                    Err(refusal.because("upsert does not change the file"))
                }
                _ => {
                    self.slots
                        .insert(name.to_owned(), Slot::Stored(file.0, file.1));
                    Ok(())
                }
            };
        }
        match self.slots.get(name) {
            None => {
                self.slots
                    .insert(name.to_owned(), Slot::Open(Dir::default()));
            }
            Some(Slot::Stored(EntryKind::Tree, _) | Slot::Open(_)) => self.open(objects, name)?,
            Some(Slot::Stored(..)) => return Err(refusal.because("a parent is a file")),
        }
        match self.slots.get_mut(name) {
            Some(Slot::Open(child)) => child.put(objects, below, file, refusal),
            _ => Err(refusal.because("a parent is a file")),
        }
    }

    /// Records every non-empty directory under (and including) this one in
    /// `out`, children first, and returns this directory's id, or `None`
    /// when it ends up empty.
    fn seal(&self, out: &mut Vec<(ObjectId, Vec<u8>)>) -> Option<ObjectId> {
        let mut entries = Vec::with_capacity(self.slots.len());
        for (name, slot) in &self.slots {
            match slot {
                Slot::Stored(kind, id) => entries.push(TreeEntry::new(name, *kind, *id)),
                Slot::Open(child) => {
                    if let Some(id) = child.seal(out) {
                        entries.push(TreeEntry::new(name, EntryKind::Tree, id));
                    }
                }
            }
        }
        if entries.is_empty() {
            return None;
        }
        let payload = encode_tree(&entries);
        let id = object_id(ObjectKind::Tree, &payload);
        out.push((id, payload));
        Some(id)
    }
}

/// Applies `changes` to the tree `base` (or the empty tree) and returns the
/// resulting root and the trees that must be stored for it.
///
/// Deletes are applied before upserts, so a file can give way to a directory
/// of the same name, or the reverse, within one set of changes. Nothing is
/// written to `objects`.
pub(super) fn derive_root_tree(
    objects: &dyn ObjectStore,
    base: Option<ObjectId>,
    changes: &[Change],
) -> Result<Derived> {
    let mut root = match base {
        Some(id) => Dir::read(objects, id)?,
        None => Dir::default(),
    };
    for change in changes {
        if let Change::Delete { path } = change {
            let names: Vec<&str> = path.components().collect();
            root.remove(
                objects,
                &names,
                &Refusal {
                    path: path.as_str(),
                },
            )?;
        }
    }
    for change in changes {
        if let Change::Upsert { path, kind, blob } = change {
            let names: Vec<&str> = path.components().collect();
            root.put(
                objects,
                &names,
                (*kind, *blob),
                &Refusal {
                    path: path.as_str(),
                },
            )?;
        }
    }
    let mut trees = Vec::new();
    let id = root.seal(&mut trees).unwrap_or_else(|| {
        let empty = object_id(ObjectKind::Tree, &[]);
        trees.push((empty, Vec::new()));
        empty
    });
    Ok(Derived { root: id, trees })
}

#[cfg(test)]
mod test;
