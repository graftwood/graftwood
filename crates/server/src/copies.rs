//! Copy and rename detection (task 4.7, ADR 0027).
//!
//! Changesets record what changed, not where content came from. When a file
//! appears at a new path, this works out whether it is really an old file
//! moved or duplicated, which lets history and blame follow content across
//! paths. It is derived data (`copies`, ADR 0023): for each changeset, the
//! files it added that look like they came from somewhere in its first
//! parent's tree.
//!
//! * A **rename** is an added file that matches a file the same changeset
//!   deleted: identical content, or at least half its lines in common.
//! * A **copy** is an added file whose content is identical to a file that
//!   still exists, which must be at least [`MIN_COPY_BYTES`] long so that
//!   trivial files do not match each other.
//!
//! Each source is used for at most one rename, and a path is only ever the
//! destination of one record. Searches are bounded, and where a bound stops
//! one the file is simply not reported, so a record is always right and a
//! missing one means "not found", not "not a copy".

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use graftwood_core::encoding::{DecodeError, Reader, Writer};
use graftwood_core::{BlobId, Change, Changeset, ChangesetId, RepoId, RepoPath};
use graftwood_store::{BlobStore, MetaStore};

use crate::derive::DerivedType;
use crate::linediff::{align, split_lines};
use crate::{Server, ServerError};

/// Lowest similarity, as a percentage of lines, that counts as a rename.
pub const MIN_SIMILARITY: u8 = 50;
/// Shortest file that is reported as an exact copy of an existing one.
pub const MIN_COPY_BYTES: usize = 16;
/// Largest file compared line by line.
const MAX_COMPARE_BYTES: usize = 256 * 1024;
/// Most (added, deleted) pairs compared line by line in one changeset.
const MAX_COMPARISONS: usize = 10_000;
/// Most files in a parent tree searched for exact copies.
const MAX_TREE_FILES: usize = 20_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CopyKind {
    /// The source was deleted by the same changeset.
    Rename,
    /// The source still exists.
    Copy,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CopyRecord {
    pub destination: RepoPath,
    pub source: RepoPath,
    pub kind: CopyKind,
    /// 100 for identical content, otherwise the share of lines in common.
    pub similarity: u8,
}

pub struct Copies;

impl DerivedType for Copies {
    type Value = Vec<CopyRecord>;
    const KIND: &'static str = "copies";
    const VERSION: u32 = 1;

    fn encode(value: &Vec<CopyRecord>) -> Vec<u8> {
        let mut w = Writer::default();
        w.varint(value.len() as u64);
        for r in value {
            w.str(r.destination.as_str())
                .str(r.source.as_str())
                .u8(match r.kind {
                    CopyKind::Rename => 0,
                    CopyKind::Copy => 1,
                })
                .u8(r.similarity);
        }
        w.finish()
    }

    fn decode(bytes: &[u8]) -> Result<Vec<CopyRecord>, DecodeError> {
        let mut r = Reader::new(bytes);
        let count = r.varint()?;
        // A record takes at least 6 bytes.
        if count.saturating_mul(6) > r.remaining() as u64 {
            return Err(DecodeError::UnexpectedEof);
        }
        let mut out: Vec<CopyRecord> = Vec::new();
        for _ in 0..count {
            let destination = RepoPath::new(r.str()?).map_err(DecodeError::from)?;
            let source = RepoPath::new(r.str()?).map_err(DecodeError::from)?;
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
                return Err(DecodeError::InvalidValue {
                    field: "similarity",
                });
            }
            if out
                .last()
                .is_some_and(|prev| prev.destination >= destination)
            {
                return Err(DecodeError::InvalidValue {
                    field: "record order",
                });
            }
            out.push(CopyRecord {
                destination,
                source,
                kind,
                similarity,
            });
        }
        r.finish()?;
        Ok(out)
    }

    fn compute<B: BlobStore, M: MetaStore>(
        server: &Server<B, M>,
        repo: &RepoId,
        _id: &ChangesetId,
        changeset: &Changeset,
        _parents: &[Arc<Vec<CopyRecord>>],
    ) -> Result<Vec<CopyRecord>, ServerError> {
        match changeset.first_parent() {
            Some(parent) => server.detect_copies(repo, parent, changeset),
            None => Ok(Vec::new()),
        }
    }
}

/// How close two paths are, for choosing among equal candidates: the same
/// file name first, then the longest shared directory prefix.
fn closeness(a: &RepoPath, b: &RepoPath) -> (bool, usize) {
    let shared = a
        .components()
        .zip(b.components())
        .take_while(|(x, y)| x == y)
        .count();
    (a.file_name() == b.file_name(), shared)
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    fn text_of(&self, repo: &RepoId, blob: &BlobId) -> Result<Option<Vec<u8>>, ServerError> {
        let blob =
            BlobStore::get(self.blobs(), repo, blob)?.ok_or(ServerError::MissingBlob(*blob))?;
        let bytes = blob.content();
        if bytes.len() > MAX_COMPARE_BYTES || bytes[..bytes.len().min(8192)].contains(&0) {
            return Ok(None);
        }
        Ok(Some(bytes.to_vec()))
    }

    fn detect_copies(
        &self,
        repo: &RepoId,
        parent: &ChangesetId,
        changeset: &Changeset,
    ) -> Result<Vec<CopyRecord>, ServerError> {
        let mut added: Vec<(RepoPath, BlobId)> = Vec::new();
        let mut deleted: Vec<(RepoPath, BlobId)> = Vec::new();
        for change in changeset.changes() {
            match change {
                Change::Upsert { path, blob, .. } => {
                    if self.file_at(repo, parent, path)?.is_none() {
                        added.push((path.clone(), *blob));
                    }
                }
                Change::Delete { path } => {
                    if let Some(entry) = self.file_at(repo, parent, path)? {
                        deleted.push((path.clone(), entry.blob));
                    }
                }
            }
        }
        if added.is_empty() {
            return Ok(Vec::new());
        }
        added.sort();
        deleted.sort();

        // Rename candidates: identical content, or enough lines in common.
        let mut candidates: Vec<(u8, usize, usize)> = Vec::new();
        let mut contents: HashMap<BlobId, Option<Vec<u8>>> = HashMap::new();
        let mut comparisons = 0;
        for (ai, (_, ablob)) in added.iter().enumerate() {
            for (di, (_, dblob)) in deleted.iter().enumerate() {
                if ablob == dblob {
                    candidates.push((100, ai, di));
                    continue;
                }
                if comparisons >= MAX_COMPARISONS {
                    continue;
                }
                comparisons += 1;
                for blob in [ablob, dblob] {
                    if !contents.contains_key(blob) {
                        let text = self.text_of(repo, blob)?;
                        contents.insert(*blob, text);
                    }
                }
                if let (Some(Some(new)), Some(Some(old))) =
                    (contents.get(ablob), contents.get(dblob))
                {
                    let (new_lines, old_lines) = (split_lines(new), split_lines(old));
                    let longest = new_lines.len().max(old_lines.len());
                    if longest == 0 {
                        continue;
                    }
                    let matched = align(&old_lines, &new_lines).iter().flatten().count();
                    let score = (matched * 100 / longest) as u8;
                    if score >= MIN_SIMILARITY {
                        candidates.push((score, ai, di));
                    }
                }
            }
        }
        // Best first. Ties go to the closer paths, then to path order, so the
        // result does not depend on the order changes were listed in.
        candidates.sort_by(|x, y| {
            y.0.cmp(&x.0)
                .then_with(|| {
                    closeness(&added[y.1].0, &deleted[y.2].0)
                        .cmp(&closeness(&added[x.1].0, &deleted[x.2].0))
                })
                .then_with(|| added[x.1].0.cmp(&added[y.1].0))
                .then_with(|| deleted[x.2].0.cmp(&deleted[y.2].0))
        });

        let mut records: Vec<CopyRecord> = Vec::new();
        let (mut used_added, mut used_deleted) = (HashSet::new(), HashSet::new());
        for (score, ai, di) in candidates {
            if used_added.contains(&ai) || used_deleted.contains(&di) {
                continue;
            }
            used_added.insert(ai);
            used_deleted.insert(di);
            records.push(CopyRecord {
                destination: added[ai].0.clone(),
                source: deleted[di].0.clone(),
                kind: CopyKind::Rename,
                similarity: score,
            });
        }

        // Exact copies of files that still exist.
        if used_added.len() < added.len() {
            let files = self.files_at(repo, parent)?;
            if files.len() <= MAX_TREE_FILES {
                let removed: HashSet<&RepoPath> = deleted.iter().map(|(p, _)| p).collect();
                let mut by_blob: HashMap<BlobId, Vec<&RepoPath>> = HashMap::new();
                for (path, entry) in &files {
                    if !removed.contains(path) {
                        by_blob.entry(entry.blob).or_default().push(path);
                    }
                }
                for (ai, (dest, blob)) in added.iter().enumerate() {
                    if used_added.contains(&ai) {
                        continue;
                    }
                    let Some(sources) = by_blob.get(blob) else {
                        continue;
                    };
                    let big_enough = BlobStore::get(self.blobs(), repo, blob)?
                        .is_some_and(|b| b.len() >= MIN_COPY_BYTES);
                    if !big_enough {
                        continue;
                    }
                    if let Some(source) = sources.iter().max_by(|x, y| {
                        closeness(dest, x)
                            .cmp(&closeness(dest, y))
                            .then_with(|| y.cmp(x))
                    }) {
                        records.push(CopyRecord {
                            destination: dest.clone(),
                            source: (*source).clone(),
                            kind: CopyKind::Copy,
                            similarity: 100,
                        });
                    }
                }
            }
        }
        records.sort_by(|a, b| a.destination.cmp(&b.destination));
        Ok(records)
    }

    /// Where the files a changeset added came from, if they came from
    /// somewhere in its first parent.
    pub fn copies_in(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
    ) -> Result<Vec<CopyRecord>, ServerError> {
        Ok((*self.derived::<Copies>(repo, id)?).clone())
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::InMemoryServer;
    use crate::testutil::*;

    fn rec(dest: &str, src: &str, kind: CopyKind, sim: u8) -> CopyRecord {
        CopyRecord {
            destination: path(dest),
            source: path(src),
            kind,
            similarity: sim,
        }
    }

    fn lines(prefix: &str, n: usize) -> String {
        (0..n)
            .map(|i| format!("{prefix} line number {i}\n"))
            .collect()
    }

    #[test]
    fn a_moved_file_is_a_rename() {
        let server = InMemoryServer::in_memory();
        let text = lines("a", 10);
        let c0 = make(
            &server,
            &[],
            &[("old/name.rs", &text), ("keep", "k\n")],
            &[],
            "c0",
        );
        let c1 = make(
            &server,
            &[c0],
            &[("new/name.rs", &text)],
            &["old/name.rs"],
            "c1",
        );
        assert_eq!(
            server.copies_in(&repo(), &c1).unwrap(),
            [rec("new/name.rs", "old/name.rs", CopyKind::Rename, 100)]
        );
        assert_eq!(
            server.copies_in(&repo(), &c0).unwrap(),
            [],
            "a root has no sources"
        );
    }

    #[test]
    fn a_moved_and_edited_file_is_a_rename_with_its_similarity() {
        let server = InMemoryServer::in_memory();
        let before = lines("x", 10);
        let after = format!("{}{}", lines("x", 8), lines("changed", 2));
        let c0 = make(&server, &[], &[("a.txt", &before)], &[], "c0");
        let c1 = make(&server, &[c0], &[("b.txt", &after)], &["a.txt"], "c1");
        assert_eq!(
            server.copies_in(&repo(), &c1).unwrap(),
            [rec("b.txt", "a.txt", CopyKind::Rename, 80)]
        );
    }

    #[test]
    fn too_different_is_not_a_rename() {
        let server = InMemoryServer::in_memory();
        let c0 = make(&server, &[], &[("a.txt", &lines("one", 10))], &[], "c0");
        let c1 = make(
            &server,
            &[c0],
            &[("b.txt", &lines("two", 10))],
            &["a.txt"],
            "c1",
        );
        assert_eq!(server.copies_in(&repo(), &c1).unwrap(), []);
        // Exactly at the threshold counts.
        let half = format!("{}{}", lines("one", 5), lines("new", 5));
        let c2 = make(&server, &[c0], &[("c.txt", &half)], &["a.txt"], "c2");
        assert_eq!(
            server.copies_in(&repo(), &c2).unwrap(),
            [rec("c.txt", "a.txt", CopyKind::Rename, 50)]
        );
    }

    #[test]
    fn a_file_duplicated_exactly_is_a_copy_of_the_nearest_original() {
        let server = InMemoryServer::in_memory();
        let text = lines("shared", 5);
        let c0 = make(
            &server,
            &[],
            &[
                ("lib/a/util.rs", &text),
                ("lib/b/util.rs", &text),
                ("other/x.rs", &text),
            ],
            &[],
            "c0",
        );
        let c1 = make(
            &server,
            &[c0],
            &[("lib/b/helper.rs", &text), ("lib/a/util2.rs", &text)],
            &[],
            "c1",
        );
        assert_eq!(
            server.copies_in(&repo(), &c1).unwrap(),
            [
                rec("lib/a/util2.rs", "lib/a/util.rs", CopyKind::Copy, 100),
                rec("lib/b/helper.rs", "lib/b/util.rs", CopyKind::Copy, 100),
            ],
            "each copy names the original in its own directory"
        );
    }

    #[test]
    fn tiny_files_are_not_copies_of_each_other() {
        let server = InMemoryServer::in_memory();
        let c0 = make(&server, &[], &[("a", "x\n")], &[], "c0");
        let c1 = make(&server, &[c0], &[("b", "x\n")], &[], "c1");
        assert_eq!(server.copies_in(&repo(), &c1).unwrap(), []);
    }

    #[test]
    fn modified_files_and_new_content_are_not_copies() {
        let server = InMemoryServer::in_memory();
        let c0 = make(&server, &[], &[("a", &lines("a", 6))], &[], "c0");
        let c1 = make(
            &server,
            &[c0],
            &[("a", &lines("changed", 6)), ("fresh", &lines("fresh", 6))],
            &[],
            "c1",
        );
        assert_eq!(server.copies_in(&repo(), &c1).unwrap(), []);
    }

    #[test]
    fn a_deleted_file_renames_to_only_one_destination() {
        let server = InMemoryServer::in_memory();
        let text = lines("only", 6);
        let c0 = make(&server, &[], &[("src", &text)], &[], "c0");
        let c1 = make(
            &server,
            &[c0],
            &[("dst1", &text), ("dst2", &text)],
            &["src"],
            "c1",
        );
        let records = server.copies_in(&repo(), &c1).unwrap();
        // One destination gets the rename. The other cannot be a copy of a
        // file that no longer exists.
        assert_eq!(records, [rec("dst1", "src", CopyKind::Rename, 100)]);
    }

    #[test]
    fn a_rename_beats_a_copy_for_the_same_content() {
        let server = InMemoryServer::in_memory();
        let text = lines("t", 6);
        let c0 = make(&server, &[], &[("keep", &text), ("move", &text)], &[], "c0");
        let c1 = make(&server, &[c0], &[("moved", &text)], &["move"], "c1");
        assert_eq!(
            server.copies_in(&repo(), &c1).unwrap(),
            [rec("moved", "move", CopyKind::Rename, 100)]
        );
    }

    #[test]
    fn records_round_trip_and_reject_damage() {
        let value = vec![
            rec("a/b", "c/d", CopyKind::Rename, 77),
            rec("z", "y", CopyKind::Copy, 100),
        ];
        let bytes = Copies::encode(&value);
        assert_eq!(Copies::decode(&bytes).unwrap(), value);
        assert_eq!(Copies::decode(&Copies::encode(&vec![])).unwrap(), vec![]);
        for len in 0..bytes.len() {
            assert!(Copies::decode(&bytes[..len]).is_err(), "prefix {len}");
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(Copies::decode(&longer).is_err());
        let unsorted = Copies::encode(&vec![
            rec("z", "a", CopyKind::Copy, 100),
            rec("b", "a", CopyKind::Copy, 100),
        ]);
        assert!(Copies::decode(&unsorted).is_err());
        let mut w = Writer::default();
        w.varint(1).str("a").str("b").u8(0).u8(101);
        assert!(Copies::decode(&w.finish()).is_err());
        let mut w = Writer::default();
        w.varint(u64::MAX);
        assert!(Copies::decode(&w.finish()).is_err());
    }

    #[test]
    fn eager_detection_runs_at_creation() {
        let server = InMemoryServer::in_memory().with_eager::<Copies>();
        let text = lines("e", 5);
        let c0 = make(&server, &[], &[("a", &text)], &[], "c0");
        let c1 = make(&server, &[c0], &[("b", &text)], &["a"], "c1");
        let stored = graftwood_store::DerivedStore::get(
            server.meta(),
            &repo(),
            Copies::KIND,
            Copies::VERSION,
            &c1,
        )
        .unwrap()
        .expect("stored at creation");
        assert_eq!(Copies::decode(&stored).unwrap().len(), 1);
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(40))]

        #[test]
        fn records_are_always_consistent_with_the_changeset(
            before in prop::collection::btree_map(0usize..8, 0usize..4, 0..8),
            added in prop::collection::btree_map(8usize..14, 0usize..4, 0..6),
            removed in prop::collection::btree_set(0usize..8, 0..5),
        ) {
            // Contents come from a small pool, so exact matches are common.
            let pool = [lines("p0", 6), lines("p1", 6), format!("{}{}", lines("p0", 3), lines("p2", 3)), lines("p3", 1)];
            let name = |i: usize| format!("dir{}/f{i}", i % 3);
            let server = InMemoryServer::in_memory();
            let base_files: Vec<(String, &str)> = before.iter().map(|(i, c)| (name(*i), pool[*c].as_str())).collect();
            let base_refs: Vec<(&str, &str)> = base_files.iter().map(|(n, c)| (n.as_str(), *c)).collect();
            let c0 = make(&server, &[], &base_refs, &[], "c0");

            let new_files: Vec<(String, &str)> = added.iter().map(|(i, c)| (name(*i), pool[*c].as_str())).collect();
            let new_refs: Vec<(&str, &str)> = new_files.iter().map(|(n, c)| (n.as_str(), *c)).collect();
            let gone: Vec<String> = removed.iter().filter(|i| before.contains_key(i)).map(|i| name(*i)).collect();
            let gone_refs: Vec<&str> = gone.iter().map(String::as_str).collect();
            let c1 = make(&server, &[c0], &new_refs, &gone_refs, "c1");

            let records = server.copies_in(&repo(), &c1).unwrap();
            let mut seen_dest = HashSet::new();
            let mut seen_src = HashSet::new();
            for r in &records {
                prop_assert!(new_files.iter().any(|(n, _)| *n == r.destination.as_str()), "destination was added");
                prop_assert!(seen_dest.insert(r.destination.clone()), "one record per destination");
                let source_existed = base_files.iter().any(|(n, _)| *n == r.source.as_str());
                prop_assert!(source_existed, "the source existed in the parent");
                let was_removed = gone.iter().any(|g| *g == r.source.as_str());
                match r.kind {
                    CopyKind::Rename => {
                        prop_assert!(was_removed);
                        prop_assert!(r.similarity >= MIN_SIMILARITY);
                        prop_assert!(seen_src.insert(r.source.clone()), "a source renames once");
                    }
                    CopyKind::Copy => {
                        prop_assert!(!was_removed);
                        prop_assert_eq!(r.similarity, 100);
                    }
                }
            }
            // Completeness for exact content: an added file identical to one
            // that survives is always reported, unless the file is tiny.
            for (dest, content) in &new_files {
                let twin_survives = base_files.iter().any(|(n, c)| c == content && !gone.contains(n));
                if twin_survives && content.len() >= MIN_COPY_BYTES {
                    prop_assert!(records.iter().any(|r| r.destination.as_str() == dest), "{dest} should be a copy");
                }
            }
        }
    }
}
