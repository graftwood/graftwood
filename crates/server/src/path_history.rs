//! History of a path (task 4.5, ADR 0025).
//!
//! The history of a path is the changesets on the first-parent line from a
//! starting changeset that changed it, newest first. For a file that is the
//! changesets that touched it. For a directory it is those that touched
//! anything beneath it. A change at a parent of the path (a file replacing the
//! directory, say) counts too, since it changes what is at the path.
//!
//! First-parent history is the right line because a changeset stores its
//! changes relative to its first parent (a merge lists what the merge brought
//! in), so each changeset on the line says everything that happened to the
//! path at that step.
//!
//! Walking that line one changeset at a time costs as much as the history is
//! long, so this adds a derived type, [`PathIndex`]: for each changeset, a
//! small bloom filter of the paths it touched, and filters for the unions over
//! the 4, 16, 64 and 256 changesets below it, each with a pointer to where that
//! stretch ends. A query jumps over any stretch whose filter says it cannot
//! have touched the path. A bloom filter has no false negatives, so a jump
//! never skips a change. False positives only cost a look at the changesets
//! in the stretch, so answers are exact whatever the filters say.

use std::sync::Arc;

use graftwood_core::encoding::{DecodeError, Reader, Writer};
use graftwood_core::{Change, Changeset, ChangesetId, RepoId, RepoPath};
use graftwood_store::{BlobStore, MetaStore};

use crate::derive::DerivedType;
use crate::{Server, ServerError};

/// Size of every filter, in bytes.
pub const BLOOM_BYTES: usize = 512;
const BLOOM_BITS: usize = BLOOM_BYTES * 8;
const HASHES: usize = 3;
/// Jump levels: each spans four times the one below, starting at 4 changesets.
pub const LEVELS: usize = 4;

/// A bloom filter over path keys.
#[derive(Clone, PartialEq, Eq)]
pub struct Bloom(Vec<u8>);

impl std::fmt::Debug for Bloom {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let set: u32 = self.0.iter().map(|b| b.count_ones()).sum();
        write!(f, "Bloom({set}/{BLOOM_BITS} bits)")
    }
}

impl Bloom {
    pub fn new() -> Self {
        Self(vec![0; BLOOM_BYTES])
    }

    fn positions(key: &str) -> [usize; HASHES] {
        let hash = blake3::hash(key.as_bytes());
        let b = hash.as_bytes();
        std::array::from_fn(|i| {
            usize::from(u16::from_le_bytes([b[2 * i], b[2 * i + 1]])) % BLOOM_BITS
        })
    }

    pub fn insert(&mut self, key: &str) {
        for bit in Self::positions(key) {
            self.0[bit / 8] |= 1 << (bit % 8);
        }
    }

    /// `false` means the key was definitely never inserted.
    pub fn may_contain(&self, key: &str) -> bool {
        Self::positions(key)
            .into_iter()
            .all(|bit| self.0[bit / 8] & (1 << (bit % 8)) != 0)
    }

    pub fn union_with(&mut self, other: &Bloom) {
        for (a, b) in self.0.iter_mut().zip(&other.0) {
            *a |= b;
        }
    }
}

impl Default for Bloom {
    fn default() -> Self {
        Self::new()
    }
}

/// The keys a change inserts: the path itself and each directory above it as
/// "this or something below changed" (`D:`), and the path as itself (`F:`).
fn insert_change_keys(bloom: &mut Bloom, path: &str) {
    bloom.insert(&format!("F:{path}"));
    let mut end = 0;
    for component in path.split('/') {
        end += component.len();
        bloom.insert(&format!("D:{}", &path[..end]));
        end += 1;
    }
}

/// Whether a stretch summarised by `bloom` might contain a change touching
/// `query`: one at the query path, beneath it, or at one of its parents.
fn may_touch(bloom: &Bloom, query: &str) -> bool {
    if bloom.may_contain(&format!("D:{query}")) {
        return true;
    }
    let mut end = 0;
    let components: Vec<&str> = query.split('/').collect();
    for component in &components[..components.len() - 1] {
        end += component.len();
        if bloom.may_contain(&format!("F:{}", &query[..end])) {
            return true;
        }
        end += 1;
    }
    false
}

/// The exact rule: a change touches `query` if the two paths are equal or one
/// is inside the other.
pub fn touches(change_path: &str, query: &str) -> bool {
    fn inside(inner: &str, outer: &str) -> bool {
        inner.len() > outer.len()
            && inner.starts_with(outer)
            && inner.as_bytes()[outer.len()] == b'/'
    }
    change_path == query || inside(change_path, query) || inside(query, change_path)
}

fn change_path(change: &Change) -> &RepoPath {
    match change {
        Change::Upsert { path, .. } | Change::Delete { path } => path,
    }
}

/// A jump over a stretch of first-parent history.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Jump {
    /// Where the stretch ends: the first changeset after it.
    pub target: ChangesetId,
    /// Everything touched by the stretch's changesets.
    pub bloom: Bloom,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathIndexValue {
    /// What this changeset itself touched.
    pub own: Bloom,
    /// `jumps[l]` spans `4^(l+1)` changesets starting at this one. Present
    /// only while the first-parent line is that long.
    pub jumps: Vec<Jump>,
}

pub struct PathIndex;

impl DerivedType for PathIndex {
    type Value = PathIndexValue;
    const KIND: &'static str = "path-index";
    const VERSION: u32 = 1;

    fn encode(value: &PathIndexValue) -> Vec<u8> {
        let mut w = Writer::default();
        w.bytes(&value.own.0).varint(value.jumps.len() as u64);
        for jump in &value.jumps {
            w.id(jump.target.as_bytes()).bytes(&jump.bloom.0);
        }
        w.finish()
    }

    fn decode(bytes: &[u8]) -> Result<PathIndexValue, DecodeError> {
        let mut r = Reader::new(bytes);
        let bloom = |r: &mut Reader<'_>| -> Result<Bloom, DecodeError> {
            let raw = r.bytes()?;
            if raw.len() != BLOOM_BYTES {
                return Err(DecodeError::InvalidValue {
                    field: "bloom filter size",
                });
            }
            Ok(Bloom(raw.to_vec()))
        };
        let own = bloom(&mut r)?;
        let count = r.varint()?;
        if count > LEVELS as u64 {
            return Err(DecodeError::InvalidValue {
                field: "jump count",
            });
        }
        let mut jumps = Vec::new();
        for _ in 0..count {
            jumps.push(Jump {
                target: ChangesetId::from_bytes(r.id()?),
                bloom: bloom(&mut r)?,
            });
        }
        r.finish()?;
        Ok(PathIndexValue { own, jumps })
    }

    fn compute<B: BlobStore, M: MetaStore>(
        server: &Server<B, M>,
        repo: &RepoId,
        id: &ChangesetId,
        changeset: &Changeset,
        _parents: &[Arc<PathIndexValue>],
    ) -> Result<PathIndexValue, ServerError> {
        let mut own = Bloom::new();
        for change in changeset.changes() {
            insert_change_keys(&mut own, change_path(change).as_str());
        }
        let mut value = PathIndexValue {
            own,
            jumps: Vec::new(),
        };

        // One hop from `x` at `level` (0 is a single first-parent step),
        // giving where it lands and what it passes over.
        let hop = |value: &PathIndexValue,
                   x: &ChangesetId,
                   level: usize|
         -> Result<Option<(ChangesetId, Bloom)>, ServerError> {
            let found = if *x == *id {
                Some(value.clone())
            } else {
                Some((*server.derived::<PathIndex>(repo, x)?).clone())
            };
            let v = found.expect("always set");
            if level == 0 {
                Ok(server
                    .parents_of(repo, x)?
                    .first()
                    .map(|p| (*p, v.own.clone())))
            } else {
                Ok(v.jumps.get(level - 1).map(|j| (j.target, j.bloom.clone())))
            }
        };

        for level in 1..=LEVELS {
            let mut bloom = Bloom::new();
            let mut at = *id;
            let mut complete = true;
            for _ in 0..4 {
                match hop(&value, &at, level - 1)? {
                    Some((next, passed)) => {
                        bloom.union_with(&passed);
                        at = next;
                    }
                    None => {
                        complete = false;
                        break;
                    }
                }
            }
            if !complete {
                break;
            }
            value.jumps.push(Jump { target: at, bloom });
        }
        Ok(value)
    }
}

/// Where to resume a path-history listing: the next changeset to look at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PathHistoryCursor(pub ChangesetId);

impl PathHistoryCursor {
    pub fn to_bytes(&self) -> Vec<u8> {
        self.0.as_bytes().to_vec()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ServerError> {
        let raw: [u8; 32] = bytes.try_into().map_err(|_| ServerError::BadCursor)?;
        Ok(Self(ChangesetId::from_bytes(raw)))
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathHistoryEntry {
    pub id: ChangesetId,
    pub changeset: Changeset,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PathHistoryPage {
    /// Changesets that touched the path, newest first.
    pub entries: Vec<PathHistoryEntry>,
    /// Where to continue, or `None` when history is exhausted. A page can be
    /// empty with a cursor: the call reached its scan limit without finding
    /// anything yet.
    pub next: Option<PathHistoryCursor>,
    /// How many changesets this call examined one by one (stretches skipped
    /// by the index are not counted).
    pub scanned: usize,
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// A page of the history of `path`, from `start` or from `cursor` when
    /// resuming (`start` is then ignored). See the module documentation.
    pub fn path_history(
        &self,
        repo: &RepoId,
        start: &ChangesetId,
        path: &RepoPath,
        cursor: Option<PathHistoryCursor>,
        limit: usize,
    ) -> Result<PathHistoryPage, ServerError> {
        self.path_history_with(repo, start, path, cursor, limit, true)
    }

    fn path_history_with(
        &self,
        repo: &RepoId,
        start: &ChangesetId,
        path: &RepoPath,
        cursor: Option<PathHistoryCursor>,
        limit: usize,
        use_index: bool,
    ) -> Result<PathHistoryPage, ServerError> {
        let limit = limit.clamp(1, self.limits().max_history_page.max(1));
        let budget = self.limits().max_path_scan.max(1);
        let query = path.as_str();
        let mut current = Some(cursor.map_or(*start, |c| c.0));
        let mut entries = Vec::new();
        let mut scanned = 0;

        while let Some(at) = current {
            if use_index
                && let Some(index) = self.derived_stored::<PathIndex>(repo, &at)?
                && let Some(jump) = index
                    .jumps
                    .iter()
                    .rev()
                    .find(|j| !may_touch(&j.bloom, query))
            {
                current = Some(jump.target);
                continue;
            }
            if scanned >= budget {
                break;
            }
            scanned += 1;
            let changeset = self.changeset(repo, &at)?;
            let next = changeset.first_parent().copied();
            if changeset
                .changes()
                .iter()
                .any(|c| touches(change_path(c).as_str(), query))
            {
                entries.push(PathHistoryEntry { id: at, changeset });
                if entries.len() == limit {
                    current = next;
                    break;
                }
            }
            current = next;
        }
        Ok(PathHistoryPage {
            entries,
            next: current.map(PathHistoryCursor),
            scanned,
        })
    }

    /// The unindexed version, the reference for tests.
    #[cfg(test)]
    pub(crate) fn path_history_walk(
        &self,
        repo: &RepoId,
        start: &ChangesetId,
        path: &RepoPath,
        cursor: Option<PathHistoryCursor>,
        limit: usize,
    ) -> Result<PathHistoryPage, ServerError> {
        self.path_history_with(repo, start, path, cursor, limit, false)
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::InMemoryServer;
    use crate::testutil::*;

    fn all_pages(
        server: &InMemoryServer,
        start: &ChangesetId,
        path: &RepoPath,
        limit: usize,
        indexed: bool,
    ) -> Vec<ChangesetId> {
        let mut out = Vec::new();
        let mut cursor = None;
        for _ in 0..100_000 {
            let page = if indexed {
                server
                    .path_history(&repo(), start, path, cursor, limit)
                    .unwrap()
            } else {
                server
                    .path_history_walk(&repo(), start, path, cursor, limit)
                    .unwrap()
            };
            out.extend(page.entries.iter().map(|e| e.id));
            match page.next {
                Some(next) => cursor = Some(next),
                None => return out,
            }
        }
        panic!("paging did not end");
    }

    #[test]
    fn touches_means_equal_inside_or_containing() {
        assert!(touches("a/b", "a/b"));
        assert!(touches("a/b/c", "a/b"), "a change inside a directory");
        assert!(touches("a", "a/b"), "a change at a parent");
        assert!(!touches("a/bc", "a/b"), "a sibling with a longer name");
        assert!(!touches("a/b", "a/bc"));
        assert!(!touches("a/x", "a/b"));
        assert!(!touches("b", "a"));
    }

    #[test]
    fn a_filter_never_forgets_what_was_put_in_it() {
        let mut bloom = Bloom::new();
        let paths = [
            "src/main.rs",
            "src/lib/mod.rs",
            "README.md",
            "a/b/c/d/e.txt",
        ];
        for p in paths {
            insert_change_keys(&mut bloom, p);
        }
        for p in paths {
            assert!(may_touch(&bloom, p));
        }
        for dir in ["src", "src/lib", "a", "a/b/c"] {
            assert!(may_touch(&bloom, dir), "{dir}");
        }
        // A child of a changed file counts too: the file was a parent.
        assert!(may_touch(&bloom, "README.md/inner"));
        assert!(!may_touch(&bloom, "docs/guide.md"));
        assert!(!Bloom::new().may_contain("anything"));
    }

    proptest! {
        #[test]
        fn blooms_have_no_false_negatives_and_unions_keep_everything(
            a in prop::collection::vec("[a-c]{1,3}(/[a-c]{1,3}){0,3}", 0..20),
            b in prop::collection::vec("[a-c]{1,3}(/[a-c]{1,3}){0,3}", 0..20),
        ) {
            let (mut x, mut y) = (Bloom::new(), Bloom::new());
            for p in &a { insert_change_keys(&mut x, p); }
            for p in &b { insert_change_keys(&mut y, p); }
            x.union_with(&y);
            for p in a.iter().chain(&b) {
                prop_assert!(may_touch(&x, p));
            }
        }
    }

    #[test]
    fn values_round_trip_and_reject_damage() {
        let mut own = Bloom::new();
        insert_change_keys(&mut own, "x/y");
        let value = PathIndexValue {
            own: own.clone(),
            jumps: vec![Jump {
                target: ChangesetId::from_bytes([7; 32]),
                bloom: own,
            }],
        };
        let bytes = PathIndex::encode(&value);
        assert_eq!(PathIndex::decode(&bytes).unwrap(), value);
        for len in 0..bytes.len() {
            assert!(PathIndex::decode(&bytes[..len]).is_err(), "prefix {len}");
        }
        let mut longer = bytes.clone();
        longer.push(1);
        assert!(PathIndex::decode(&longer).is_err());
        // Too many jumps.
        let mut w = Writer::default();
        w.bytes(&[0; BLOOM_BYTES]).varint(99);
        assert!(PathIndex::decode(&w.finish()).is_err());
        // A filter of the wrong size.
        let mut w = Writer::default();
        w.bytes(&[0; 10]).varint(0);
        assert!(PathIndex::decode(&w.finish()).is_err());
    }

    #[test]
    fn cursors_round_trip_and_bad_ones_are_refused() {
        let c = PathHistoryCursor(ChangesetId::from_bytes([3; 32]));
        assert_eq!(PathHistoryCursor::from_bytes(&c.to_bytes()).unwrap(), c);
        assert!(PathHistoryCursor::from_bytes(&[1, 2, 3]).is_err());
        assert!(PathHistoryCursor::from_bytes(&[]).is_err());
    }

    fn sample_history(server: &InMemoryServer) -> Vec<ChangesetId> {
        // 0: add a/x, a/y, b   1: edit a/x   2: add c   3: delete a/y
        // 4: edit b   5: edit a/x   (a merge brings in side work)
        let c0 = commit_raw(
            server,
            &[],
            vec![file("a/x", "1"), file("a/y", "1"), file("b", "1")],
            "c0",
        );
        let c1 = commit_raw(server, &[c0], vec![file("a/x", "2")], "c1");
        let c2 = commit_raw(server, &[c1], vec![file("c", "1")], "c2");
        let c3 = commit_raw(server, &[c2], vec![delete("a/y")], "c3");
        let side = commit_raw(server, &[c1], vec![file("a/z", "1")], "side");
        let c4 = commit_raw(server, &[c3, side], vec![file("a/z", "1")], "merge");
        let c5 = commit_raw(server, &[c4], vec![file("a/x", "3")], "c5");
        vec![c0, c1, c2, c3, side, c4, c5]
    }

    #[test]
    fn files_and_directories_have_the_expected_histories() {
        let server = InMemoryServer::in_memory();
        let ids = sample_history(&server);
        let [c0, c1, c2, c3, side, c4, c5] = ids[..] else {
            unreachable!()
        };
        let hist = |p: &str| all_pages(&server, &c5, &path(p), 100, true);

        assert_eq!(hist("a/x"), [c5, c1, c0]);
        assert_eq!(hist("a/y"), [c3, c0], "the deletion is part of the history");
        assert_eq!(
            hist("a"),
            [c5, c4, c3, c1, c0],
            "a directory: anything beneath it"
        );
        assert_eq!(hist("c"), [c2]);
        assert_eq!(hist("nothing/here"), Vec::<ChangesetId>::new());
        // The merge's own changes are what it brought in. The side branch's
        // changeset is not on the first-parent line.
        assert!(!hist("a").contains(&side));
        // Starting lower gives the history from there.
        assert_eq!(all_pages(&server, &c2, &path("a/x"), 100, true), [c1, c0]);
    }

    #[test]
    fn paging_gives_the_same_list_at_any_page_size() {
        let server = InMemoryServer::in_memory();
        let c5 = sample_history(&server)[6];
        let whole = all_pages(&server, &c5, &path("a"), 100, true);
        for limit in 1..=6 {
            assert_eq!(
                all_pages(&server, &c5, &path("a"), limit, true),
                whole,
                "limit {limit}"
            );
        }
    }

    #[test]
    fn a_missing_start_is_an_error() {
        let server = InMemoryServer::in_memory();
        let ghost = ChangesetId::from_bytes([8; 32]);
        assert!(matches!(
            server.path_history(&repo(), &ghost, &path("a"), None, 10),
            Err(ServerError::MissingChangeset(_))
        ));
    }

    /// A long line where one path changes rarely.
    fn long_line(server: &InMemoryServer, n: usize, hot: &[usize]) -> Vec<ChangesetId> {
        let mut ids: Vec<ChangesetId> = Vec::new();
        for i in 0..n {
            let parents: Vec<ChangesetId> = ids.last().copied().into_iter().collect();
            let mut changes = vec![file(
                &format!("src/mod{}/file.rs", i % 50),
                &format!("v{i}"),
            )];
            if hot.contains(&i) {
                changes.push(file("docs/rare.md", &format!("v{i}")));
            }
            ids.push(commit_raw(server, &parents, changes, &format!("l{i}")));
        }
        ids
    }

    #[test]
    fn the_index_skips_long_stretches_that_cannot_matter() {
        let server = InMemoryServer::in_memory();
        let n = 6_000;
        let hot = [3, 2_900, 5_990];
        let ids = long_line(&server, n, &hot);
        let tip = *ids.last().unwrap();
        let rare = path("docs/rare.md");

        // Without an index every changeset is looked at.
        let plain = server
            .path_history_walk(&repo(), &tip, &rare, None, 10)
            .unwrap();
        assert_eq!(plain.entries.len(), 3);
        assert_eq!(plain.scanned, n);

        server.derived::<PathIndex>(&repo(), &tip).unwrap();
        let fast = server.path_history(&repo(), &tip, &rare, None, 10).unwrap();
        assert_eq!(
            fast.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
            plain.entries.iter().map(|e| e.id).collect::<Vec<_>>()
        );
        assert!(fast.scanned < n / 5, "scanned {} of {n}", fast.scanned);
    }

    #[test]
    fn the_scan_limit_returns_a_cursor_that_continues() {
        let server = InMemoryServer::in_memory().with_limits(crate::Limits {
            max_path_scan: 100,
            ..crate::Limits::default()
        });
        let ids = long_line(&server, 450, &[10]);
        let tip = *ids.last().unwrap();
        let rare = path("docs/rare.md");
        let first = server.path_history(&repo(), &tip, &rare, None, 5).unwrap();
        assert!(first.entries.is_empty());
        assert!(first.next.is_some());
        assert_eq!(first.scanned, 100);
        assert_eq!(all_pages(&server, &tip, &rare, 5, true), [ids[10]]);
    }

    /// Parents and edited (path number, is a delete) pairs for each changeset.
    type Spec = Vec<(Vec<usize>, Vec<(u8, bool)>)>;

    fn linear_heavy() -> impl Strategy<Value = Spec> {
        prop::collection::vec(
            (
                (any::<prop::sample::Index>(), 0u8..6),
                prop::collection::vec((0u8..8, any::<bool>()), 0..3),
            ),
            1..80,
        )
        .prop_map(|raw| {
            raw.into_iter()
                .enumerate()
                .map(|(i, ((pick, chance), edits))| {
                    let parents = if i == 0 {
                        vec![]
                    } else if chance == 0 && i > 1 {
                        vec![i - 1, pick.index(i - 1)]
                    } else {
                        vec![i - 1]
                    };
                    (parents, edits)
                })
                .collect()
        })
    }

    const PATHS: [&str; 8] = ["a", "a/b", "a/b/c", "a/d", "e", "e/f", "g/h", "g"];

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(40))]

        #[test]
        fn the_index_never_changes_an_answer(
            spec in linear_heavy(),
            covered in prop::collection::vec(any::<prop::sample::Index>(), 0..4),
            limit in 1usize..6,
        ) {
            let server = InMemoryServer::in_memory();
            let mut ids: Vec<ChangesetId> = Vec::new();
            for (i, (parents, edits)) in spec.iter().enumerate() {
                let parent_ids: Vec<ChangesetId> = parents.iter().map(|p| ids[*p]).collect();
                // Distinct paths only: a changeset changes a path once.
                let mut seen = std::collections::BTreeSet::new();
                let mut changes = vec![];
                for (p, is_delete) in edits {
                    let name = PATHS[*p as usize];
                    if seen.insert(name) {
                        changes.push(if *is_delete { delete(name) } else { file(name, &i.to_string()) });
                    }
                }
                changes.push(file("unrelated", &i.to_string()));
                ids.push(commit_raw(&server, &parent_ids, changes, &format!("q{i}")));
            }
            // Partial coverage first, then full.
            for pick in &covered {
                server.derived::<PathIndex>(&repo(), &ids[pick.index(ids.len())]).unwrap();
            }
            let tip = *ids.last().unwrap();
            let check = |server: &InMemoryServer| -> Result<(), TestCaseError> {
                for p in PATHS.iter().chain(&["x", "a/b/c/d"]) {
                    let rp = path(p);
                    for start in [tip, ids[ids.len() / 2]] {
                        prop_assert_eq!(
                            all_pages(server, &start, &rp, limit, true),
                            all_pages(server, &start, &rp, limit, false),
                            "path {} start {:?}", p, start
                        );
                    }
                }
                Ok(())
            };
            check(&server)?;
            server.derived::<PathIndex>(&repo(), &tip).unwrap();
            check(&server)?;
        }
    }
}
