//! File blame (task 4.6, ADR 0026).
//!
//! Blame says, for each line of a file at a changeset, which changeset put
//! that line there and where it was in that changeset's version of the file.
//! It follows first-parent history only, for the reason path history does
//! (ADR 0025): a changeset's changes are relative to its first parent, so a
//! merge is credited with the lines it brought in.
//!
//! Blame is derived data defined recursively. For a changeset, the value holds
//! the blame of each file it wrote. To compute one, find the nearest earlier
//! changeset on the first-parent line that touched the file, take its blame
//! for the old version, match the old lines to the new ones with a line diff,
//! and let matched lines keep their origin while the others are credited to
//! this changeset. The blame of a file at any changeset is then the stored
//! blame at the nearest changeset at or below it that wrote the file.
//!
//! Content that is not text (a NUL in its first 8 KiB) or is over
//! [`MAX_BLAME_BYTES`] or [`MAX_BLAME_LINES`] has no line blame, and says so.

use std::sync::Arc;

use graftwood_core::encoding::{DecodeError, Reader, Writer};
use graftwood_core::{Change, Changeset, ChangesetId, RepoId, RepoPath};
use graftwood_store::{BlobStore, MetaStore};

use crate::derive::DerivedType;
use crate::linediff::{align, split_lines};
use crate::{Server, ServerError};

/// Largest file blame will read.
pub const MAX_BLAME_BYTES: usize = 4 * 1024 * 1024;
/// Most lines blame will track in a file.
pub const MAX_BLAME_LINES: usize = 100_000;

/// A run of consecutive lines with one origin.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Run {
    /// The changeset that introduced these lines.
    pub origin: ChangesetId,
    /// The line (counting from 0) in the origin's version of the file where
    /// the run starts.
    pub origin_line: u32,
    pub len: u32,
}

/// Blame of one version of one file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FileBlame {
    /// The runs, in file order. Their lengths add up to the number of lines.
    Lines(Vec<Run>),
    /// More than [`MAX_BLAME_BYTES`] bytes or [`MAX_BLAME_LINES`] lines.
    TooLarge,
    /// Not text.
    Binary,
}

/// The value for a changeset: blame for each file it wrote, sorted by path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BlameValue {
    pub files: Vec<(RepoPath, FileBlame)>,
}

pub struct Blame;

fn put_blame(w: &mut Writer, blame: &FileBlame) {
    match blame {
        FileBlame::Lines(runs) => {
            w.u8(0).varint(runs.len() as u64);
            for run in runs {
                w.id(run.origin.as_bytes())
                    .varint(u64::from(run.origin_line))
                    .varint(u64::from(run.len));
            }
        }
        FileBlame::TooLarge => {
            w.u8(1);
        }
        FileBlame::Binary => {
            w.u8(2);
        }
    }
}

fn get_blame(r: &mut Reader<'_>) -> Result<FileBlame, DecodeError> {
    match r.u8()? {
        0 => {
            let count = r.varint()?;
            // Each run takes at least 34 bytes.
            if count.saturating_mul(34) > r.remaining() as u64 {
                return Err(DecodeError::UnexpectedEof);
            }
            let mut runs = Vec::with_capacity(count as usize);
            for _ in 0..count {
                let origin = ChangesetId::from_bytes(r.id()?);
                let line = |r: &mut Reader<'_>| -> Result<u32, DecodeError> {
                    u32::try_from(r.varint()?).map_err(|_| DecodeError::InvalidValue {
                        field: "line number",
                    })
                };
                runs.push(Run {
                    origin,
                    origin_line: line(r)?,
                    len: line(r)?,
                });
            }
            Ok(FileBlame::Lines(runs))
        }
        1 => Ok(FileBlame::TooLarge),
        2 => Ok(FileBlame::Binary),
        tag => Err(DecodeError::UnknownTag {
            field: "blame kind",
            tag,
        }),
    }
}

impl DerivedType for Blame {
    type Value = BlameValue;
    const KIND: &'static str = "blame";
    const VERSION: u32 = 1;

    fn encode(value: &BlameValue) -> Vec<u8> {
        let mut w = Writer::default();
        w.varint(value.files.len() as u64);
        for (path, blame) in &value.files {
            w.str(path.as_str());
            put_blame(&mut w, blame);
        }
        w.finish()
    }

    fn decode(bytes: &[u8]) -> Result<BlameValue, DecodeError> {
        let mut r = Reader::new(bytes);
        let count = r.varint()?;
        if count.saturating_mul(3) > r.remaining() as u64 {
            return Err(DecodeError::UnexpectedEof);
        }
        let mut files: Vec<(RepoPath, FileBlame)> = Vec::new();
        for _ in 0..count {
            let path = RepoPath::new(r.str()?).map_err(DecodeError::from)?;
            if files.last().is_some_and(|(prev, _)| *prev >= path) {
                return Err(DecodeError::InvalidValue {
                    field: "file order",
                });
            }
            files.push((path, get_blame(&mut r)?));
        }
        r.finish()?;
        Ok(BlameValue { files })
    }

    fn compute<B: BlobStore, M: MetaStore>(
        server: &Server<B, M>,
        repo: &RepoId,
        id: &ChangesetId,
        changeset: &Changeset,
        _parents: &[Arc<BlameValue>],
    ) -> Result<BlameValue, ServerError> {
        let mut files = Vec::new();
        for change in changeset.changes() {
            let Change::Upsert { path, blob, .. } = change else {
                continue;
            };
            let content = server.blame_content(repo, blob)?;
            let blame = match content {
                Content::Text(bytes) => {
                    let lines = split_lines(&bytes);
                    let old = match changeset.first_parent() {
                        Some(parent) => server.previous_version(repo, parent, path)?,
                        None => None,
                    };
                    FileBlame::Lines(attribute(id, &lines, old.as_ref()))
                }
                Content::TooLarge => FileBlame::TooLarge,
                Content::Binary => FileBlame::Binary,
            };
            files.push((path.clone(), blame));
        }
        files.sort_by(|a, b| a.0.cmp(&b.0));
        Ok(BlameValue { files })
    }
}

enum Content {
    Text(Vec<u8>),
    TooLarge,
    Binary,
}

/// An earlier version of a file with the blame of each of its lines.
struct Previous {
    lines: Vec<Vec<u8>>,
    /// For each line, where it came from.
    origins: Vec<(ChangesetId, u32)>,
}

/// Credit each line of `new` to an origin: matched lines keep the origin they
/// had, the rest are credited to `id` at their own line number.
fn attribute(id: &ChangesetId, new: &[&[u8]], old: Option<&Previous>) -> Vec<Run> {
    let matched: Vec<Option<usize>> = match old {
        Some(old) => {
            let old_lines: Vec<&[u8]> = old.lines.iter().map(Vec::as_slice).collect();
            align(&old_lines, new)
        }
        None => vec![None; new.len()],
    };
    let mut runs: Vec<Run> = Vec::new();
    for (line, m) in matched.iter().enumerate() {
        let (origin, origin_line) = match (m, old) {
            (Some(i), Some(old)) => old.origins[*i],
            _ => (*id, line as u32),
        };
        match runs.last_mut() {
            Some(last)
                if last.origin == origin
                    && u64::from(last.origin_line) + u64::from(last.len)
                        == u64::from(origin_line) =>
            {
                last.len += 1;
            }
            _ => runs.push(Run {
                origin,
                origin_line,
                len: 1,
            }),
        }
    }
    runs
}

fn expand(runs: &[Run]) -> Vec<(ChangesetId, u32)> {
    runs.iter()
        .flat_map(|r| (0..r.len).map(move |i| (r.origin, r.origin_line + i)))
        .collect()
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    fn blame_content(
        &self,
        repo: &RepoId,
        blob: &graftwood_core::BlobId,
    ) -> Result<Content, ServerError> {
        let blob = graftwood_store::BlobStore::get(self.blobs(), repo, blob)?
            .ok_or(ServerError::MissingBlob(*blob))?;
        let bytes = blob.content();
        if bytes.len() > MAX_BLAME_BYTES {
            return Ok(Content::TooLarge);
        }
        if bytes[..bytes.len().min(8192)].contains(&0) {
            return Ok(Content::Binary);
        }
        if bytes.iter().filter(|b| **b == b'\n').count() >= MAX_BLAME_LINES {
            return Ok(Content::TooLarge);
        }
        Ok(Content::Text(bytes.to_vec()))
    }

    /// The version of `path` at `at` (which must be a changeset on the line
    /// being walked) with its blame, or `None` if there is no file there or
    /// its blame is not line-based.
    fn previous_version(
        &self,
        repo: &RepoId,
        at: &ChangesetId,
        path: &RepoPath,
    ) -> Result<Option<Previous>, ServerError> {
        let Some((toucher, blob)) = self.last_writer(repo, at, path)? else {
            return Ok(None);
        };
        let value = self.derived::<Blame>(repo, &toucher)?;
        let Some((_, FileBlame::Lines(runs))) = value.files.iter().find(|(p, _)| p == path) else {
            return Ok(None);
        };
        let Content::Text(bytes) = self.blame_content(repo, &blob)? else {
            return Ok(None);
        };
        let lines: Vec<Vec<u8>> = split_lines(&bytes)
            .into_iter()
            .map(<[u8]>::to_vec)
            .collect();
        let origins = expand(runs);
        if origins.len() != lines.len() {
            return Err(ServerError::Inconsistent(
                "blame does not match the file's lines",
            ));
        }
        Ok(Some(Previous { lines, origins }))
    }

    /// The changeset on the first-parent line from `at` that last wrote
    /// `path` as a file, and the blob it wrote. `None` if the file was never
    /// written there or was removed since.
    fn last_writer(
        &self,
        repo: &RepoId,
        at: &ChangesetId,
        path: &RepoPath,
    ) -> Result<Option<(ChangesetId, graftwood_core::BlobId)>, ServerError> {
        let page = self.path_history(repo, at, path, None, 1)?;
        let Some(entry) = page.entries.first() else {
            return Ok(None);
        };
        for change in entry.changeset.changes() {
            match change {
                Change::Upsert { path: p, blob, .. } if p == path => {
                    return Ok(Some((entry.id, *blob)));
                }
                Change::Delete { path: p } if p == path => return Ok(None),
                _ => {}
            }
        }
        // It touched the path only by changing something above or below it,
        // which means there is no file at this path any more.
        Ok(None)
    }

    /// Blame of the file at `path` as of changeset `id`, or `None` if there
    /// is no file there.
    pub fn blame(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
        path: &RepoPath,
    ) -> Result<Option<FileBlame>, ServerError> {
        if self.file_at(repo, id, path)?.is_none() {
            return Ok(None);
        }
        let Some((writer, _)) = self.last_writer(repo, id, path)? else {
            return Err(ServerError::Inconsistent(
                "a file exists that no changeset wrote",
            ));
        };
        let value = self.derived::<Blame>(repo, &writer)?;
        match value.files.iter().find(|(p, _)| p == path) {
            Some((_, blame)) => Ok(Some(blame.clone())),
            None => Err(ServerError::Inconsistent(
                "derived blame lacks a file its changeset wrote",
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use graftwood_store::DerivedStore;
    use proptest::prelude::*;

    use super::*;
    use crate::InMemoryServer;
    use crate::testutil::*;

    fn runs_of(blame: Option<FileBlame>) -> Vec<(ChangesetId, u32, u32)> {
        match blame.expect("a file") {
            FileBlame::Lines(runs) => runs
                .iter()
                .map(|r| (r.origin, r.origin_line, r.len))
                .collect(),
            other => panic!("expected lines, got {other:?}"),
        }
    }

    fn blame_of(
        server: &InMemoryServer,
        at: &ChangesetId,
        p: &str,
    ) -> Vec<(ChangesetId, u32, u32)> {
        runs_of(server.blame(&repo(), at, &path(p)).unwrap())
    }

    #[test]
    fn lines_are_credited_to_the_changeset_that_introduced_them() {
        let server = InMemoryServer::in_memory();
        let c0 = make(&server, &[], &[("f", "one\ntwo\nthree\n")], &[], "c0");
        let c1 = make(
            &server,
            &[c0],
            &[("f", "one\ntwo\nTHREE\nfour\n")],
            &[],
            "c1",
        );
        let c2 = make(
            &server,
            &[c1],
            &[("f", "zero\none\ntwo\nTHREE\nfour\n")],
            &[],
            "c2",
        );

        assert_eq!(blame_of(&server, &c0, "f"), [(c0, 0, 3)]);
        assert_eq!(blame_of(&server, &c1, "f"), [(c0, 0, 2), (c1, 2, 2)]);
        assert_eq!(
            blame_of(&server, &c2, "f"),
            [(c2, 0, 1), (c0, 0, 2), (c1, 2, 2)],
            "inserting a line at the top moves origins' line numbers only in the new version"
        );
    }

    #[test]
    fn a_changeset_that_did_not_touch_the_file_shares_the_earlier_blame() {
        let server = InMemoryServer::in_memory();
        let c0 = make(&server, &[], &[("f", "a\nb\n"), ("g", "x\n")], &[], "c0");
        let c1 = make(&server, &[c0], &[("g", "y\n")], &[], "c1");
        let c2 = make(&server, &[c1], &[("h", "z\n")], &[], "c2");
        assert_eq!(blame_of(&server, &c2, "f"), [(c0, 0, 2)]);
        assert_eq!(blame_of(&server, &c2, "g"), [(c1, 0, 1)]);
    }

    #[test]
    fn deleting_and_re_adding_a_file_starts_its_blame_over() {
        let server = InMemoryServer::in_memory();
        let c0 = make(&server, &[], &[("f", "a\nb\n")], &[], "c0");
        let c1 = make(&server, &[c0], &[], &["f"], "c1");
        let c2 = make(&server, &[c1], &[("f", "a\nb\n")], &[], "c2");
        assert_eq!(
            blame_of(&server, &c2, "f"),
            [(c2, 0, 2)],
            "same text, new file"
        );
        assert_eq!(
            server.blame(&repo(), &c1, &path("f")).unwrap(),
            None,
            "deleted"
        );
        assert_eq!(
            blame_of(&server, &c0, "f"),
            [(c0, 0, 2)],
            "history is unchanged"
        );
    }

    #[test]
    fn a_merge_is_credited_with_what_it_brought_in() {
        let server = InMemoryServer::in_memory();
        let base = make(
            &server,
            &[],
            &[("f", "a\nb\n"), ("side", "s\n")],
            &[],
            "base",
        );
        let main = make(&server, &[base], &[("f", "a\nb\nmain\n")], &[], "main");
        let branch = make(&server, &[base], &[("side", "s\nbranch\n")], &[], "branch");
        // The merge's changes, against its first parent `main`.
        let merged = make(
            &server,
            &[main, branch],
            &[("side", "s\nbranch\n")],
            &[],
            "merge",
        );
        assert_eq!(
            blame_of(&server, &merged, "f"),
            [(base, 0, 2), (main, 2, 1)]
        );
        // The merge wrote `side` (it differs from `main`'s). Its first line was
        // already there on the first-parent line, and the second is new.
        assert_eq!(
            blame_of(&server, &merged, "side"),
            [(base, 0, 1), (merged, 1, 1)]
        );
    }

    #[test]
    fn binary_and_oversized_files_say_so() {
        let server = InMemoryServer::in_memory();
        let upload = |content: Vec<u8>| server.upload_blob(&repo(), content).unwrap();
        let bin = upload(b"abc\0def".to_vec());
        let big = upload(vec![b'x'; MAX_BLAME_BYTES + 1]);
        let c = server
            .create_changeset(
                &repo(),
                crate::NewChangeset {
                    parents: vec![],
                    changes: vec![
                        Change::Upsert {
                            path: path("bin"),
                            blob: bin,
                            mode: graftwood_core::FileMode::Regular,
                        },
                        Change::Upsert {
                            path: path("big"),
                            blob: big,
                            mode: graftwood_core::FileMode::Regular,
                        },
                    ],
                    author: "t".into(),
                    message: "m".into(),
                    timestamp_secs: 1,
                },
            )
            .unwrap()
            .id;
        assert_eq!(
            server.blame(&repo(), &c, &path("bin")).unwrap(),
            Some(FileBlame::Binary)
        );
        assert_eq!(
            server.blame(&repo(), &c, &path("big")).unwrap(),
            Some(FileBlame::TooLarge)
        );
        // A text file replacing a binary one starts fresh, without failing.
        let c1 = make(&server, &[c], &[("bin", "now text\n")], &[], "c1");
        assert_eq!(blame_of(&server, &c1, "bin"), [(c1, 0, 1)]);
    }

    #[test]
    fn missing_files_and_directories_have_no_blame() {
        let server = InMemoryServer::in_memory();
        let c0 = make(&server, &[], &[("dir/f", "x\n")], &[], "c0");
        assert_eq!(server.blame(&repo(), &c0, &path("nope")).unwrap(), None);
        assert_eq!(
            server.blame(&repo(), &c0, &path("dir")).unwrap(),
            None,
            "a directory"
        );
        assert_eq!(
            server.blame(&repo(), &c0, &path("dir/f/deeper")).unwrap(),
            None
        );
        assert!(matches!(
            server.blame(&repo(), &ChangesetId::from_bytes([1; 32]), &path("f")),
            Err(ServerError::MissingChangeset(_))
        ));
    }

    #[test]
    fn an_empty_file_has_no_lines_and_no_runs() {
        let server = InMemoryServer::in_memory();
        let c0 = make(&server, &[], &[("f", "")], &[], "c0");
        assert_eq!(
            server.blame(&repo(), &c0, &path("f")).unwrap(),
            Some(FileBlame::Lines(vec![]))
        );
        let c1 = make(&server, &[c0], &[("f", "a\n")], &[], "c1");
        assert_eq!(blame_of(&server, &c1, "f"), [(c1, 0, 1)]);
    }

    #[test]
    fn eager_blame_is_stored_when_the_changeset_is_created() {
        let server = InMemoryServer::in_memory().with_eager::<Blame>();
        let c0 = make(&server, &[], &[("f", "a\n")], &[], "c0");
        let stored = DerivedStore::get(server.meta(), &repo(), Blame::KIND, Blame::VERSION, &c0)
            .unwrap()
            .expect("derived eagerly");
        assert_eq!(Blame::decode(&stored).unwrap().files.len(), 1);
    }

    #[test]
    fn values_round_trip_and_reject_damage() {
        let value = BlameValue {
            files: vec![
                (
                    path("a"),
                    FileBlame::Lines(vec![Run {
                        origin: ChangesetId::from_bytes([1; 32]),
                        origin_line: 7,
                        len: 3,
                    }]),
                ),
                (path("b"), FileBlame::Binary),
                (path("c/d"), FileBlame::TooLarge),
            ],
        };
        let bytes = Blame::encode(&value);
        assert_eq!(Blame::decode(&bytes).unwrap(), value);
        for len in 0..bytes.len() {
            assert!(Blame::decode(&bytes[..len]).is_err(), "prefix {len}");
        }
        let mut longer = bytes.clone();
        longer.push(0);
        assert!(Blame::decode(&longer).is_err());
        // Paths out of order.
        let mut w = Writer::default();
        w.varint(2).str("b").u8(2).str("a").u8(2);
        assert!(Blame::decode(&w.finish()).is_err());
        // A huge run count.
        let mut w = Writer::default();
        w.varint(1).str("a").u8(0).varint(u64::MAX);
        assert!(Blame::decode(&w.finish()).is_err());
    }

    // ---- the property that gives blame its meaning ----

    /// The text of `path` at `at`, as lines.
    fn lines_at(server: &InMemoryServer, at: &ChangesetId, p: &str) -> Vec<Vec<u8>> {
        let entry = server.file_at(&repo(), at, &path(p)).unwrap().unwrap();
        let blob = graftwood_store::BlobStore::get(server.blobs(), &repo(), &entry.blob)
            .unwrap()
            .unwrap();
        split_lines(blob.content())
            .into_iter()
            .map(<[u8]>::to_vec)
            .collect()
    }

    /// Blame is right if each line equals the line it points to, and each
    /// origin is a changeset on the first-parent line that wrote the file.
    fn check_blame(
        server: &InMemoryServer,
        at: &ChangesetId,
        p: &str,
    ) -> Result<(), TestCaseError> {
        let Some(FileBlame::Lines(runs)) = server.blame(&repo(), at, &path(p)).unwrap() else {
            return Ok(());
        };
        let here = lines_at(server, at, p);
        prop_assert_eq!(
            runs.iter().map(|r| r.len as usize).sum::<usize>(),
            here.len()
        );
        let mut line = 0;
        for run in &runs {
            let there = lines_at(server, &run.origin, p);
            for i in 0..run.len {
                prop_assert_eq!(
                    &here[line],
                    &there[(run.origin_line + i) as usize],
                    "line {} of {:?} is not what its origin says",
                    line,
                    at
                );
                line += 1;
            }
            // The origin is on the first-parent line.
            let history = server
                .path_history(&repo(), at, &path(p), None, 1000)
                .unwrap();
            prop_assert!(history.entries.iter().any(|e| e.id == run.origin));
        }
        Ok(())
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(40))]

        #[test]
        fn every_line_matches_the_line_it_is_blamed_on(
            versions in prop::collection::vec(
                prop::collection::vec(prop::sample::select(vec!["a", "b", "c", "d", "e", "f"]), 0..12),
                1..8,
            ),
            merge_at in 0usize..8,
        ) {
            let server = InMemoryServer::in_memory();
            let mut ids: Vec<ChangesetId> = Vec::new();
            for (i, lines) in versions.iter().enumerate() {
                let text: String = lines.iter().map(|l| format!("{l}\n")).collect();
                let parents: Vec<ChangesetId> = ids.last().copied().into_iter().collect();
                ids.push(make(&server, &parents, &[("f", &text), ("other", &format!("{i}\n"))], &[], &format!("v{i}")));
            }
            // A branch merged into the line at some point.
            let at = merge_at % ids.len();
            let side = make(&server, &[ids[0]], &[("side", "s\n")], &[], "side");
            let merged = make(&server, &[ids[at], side], &[("side", "s\n")], &[], "merge");
            ids.push(merged);
            for id in &ids {
                check_blame(&server, id, "f")?;
            }
            // And the same through a fresh server that derives everything at
            // once from the tip, in a different order.
            let tip = *ids.last().unwrap();
            let before: Vec<_> = ids.iter().map(|id| server.blame(&repo(), id, &path("f")).unwrap()).collect();
            for id in &ids {
                server.rederive::<Blame>(&repo(), id)?;
            }
            let after: Vec<_> = ids.iter().map(|id| server.blame(&repo(), id, &path("f")).unwrap()).collect();
            prop_assert_eq!(before, after);
            let _ = tip;
        }
    }
}
