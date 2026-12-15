//! Searching for files by path (task 4.8, ADR 0028).
//!
//! A pattern is matched against the whole path of every file in the tree of a
//! changeset. The pattern language is the usual glob, one path component at a
//! time:
//!
//! * `*` matches any run of characters within one component, `?` any single
//!   character;
//! * a component that is exactly `**` matches any number of components,
//!   including none, so `src/**/mod.rs` finds `src/mod.rs` and
//!   `src/a/b/mod.rs`;
//! * a pattern with no `/` matches names at any depth, as if it began with
//!   `**/`, so `*.rs` finds every Rust file.
//!
//! Directories whose names cannot lead to a match are not entered, so
//! `docs/**` visits only `docs` however large the rest of the tree is.
//! Results come in tree order (components compared one at a time), a page at
//! a time, with a cursor that resumes without revisiting what came before.

use std::fmt;

use graftwood_core::{ChangesetId, RepoId, RepoPath, TreeEntry, TreeId};
use graftwood_store::{BlobStore, MetaStore};

use crate::{FileEntry, Server, ServerError};

/// Longest pattern, in bytes.
pub const MAX_PATTERN_LEN: usize = 4096;

#[derive(Debug, PartialEq, Eq)]
pub enum PatternError {
    Empty,
    TooLong(usize),
    /// A NUL byte, an empty component (`a//b`, a leading or trailing `/`), or
    /// a `..` component.
    Invalid(&'static str),
}

impl fmt::Display for PatternError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("the pattern is empty"),
            Self::TooLong(n) => write!(
                f,
                "the pattern is {n} bytes, the limit is {MAX_PATTERN_LEN}"
            ),
            Self::Invalid(why) => write!(f, "invalid pattern: {why}"),
        }
    }
}

impl std::error::Error for PatternError {}

/// A compiled pattern.
#[derive(Clone, Debug)]
pub struct PathPattern {
    components: Vec<String>,
    case_insensitive: bool,
}

impl PathPattern {
    pub fn new(pattern: &str, case_insensitive: bool) -> Result<Self, PatternError> {
        if pattern.is_empty() {
            return Err(PatternError::Empty);
        }
        if pattern.len() > MAX_PATTERN_LEN {
            return Err(PatternError::TooLong(pattern.len()));
        }
        if pattern.contains('\0') {
            return Err(PatternError::Invalid("it contains a NUL byte"));
        }
        let mut components: Vec<String> = Vec::new();
        for part in pattern.split('/') {
            match part {
                "" => return Err(PatternError::Invalid("it has an empty component")),
                ".." => return Err(PatternError::Invalid("it has a `..` component")),
                _ => components.push(if case_insensitive {
                    part.to_lowercase()
                } else {
                    part.to_owned()
                }),
            }
        }
        if components.len() == 1 && components[0] != "**" {
            components.insert(0, "**".into());
        }
        // Consecutive `**` mean the same as one.
        components.dedup_by(|a, b| a == "**" && b == "**");
        Ok(Self {
            components,
            case_insensitive,
        })
    }

    fn start(&self) -> Vec<usize> {
        self.closure(vec![0])
    }

    /// Add the positions reachable without consuming anything: past a `**`.
    fn closure(&self, mut states: Vec<usize>) -> Vec<usize> {
        let mut i = 0;
        while i < states.len() {
            let s = states[i];
            if s < self.components.len() && self.components[s] == "**" && !states.contains(&(s + 1))
            {
                states.push(s + 1);
            }
            i += 1;
        }
        states.sort_unstable();
        states.dedup();
        states
    }

    /// The positions after consuming one more path component.
    fn step(&self, states: &[usize], component: &str) -> Vec<usize> {
        let lowered;
        let component = if self.case_insensitive {
            lowered = component.to_lowercase();
            lowered.as_str()
        } else {
            component
        };
        let mut next = Vec::new();
        for &s in states {
            let Some(p) = self.components.get(s) else {
                continue;
            };
            if p == "**" {
                next.push(s);
            } else if glob(p, component) {
                next.push(s + 1);
            }
        }
        self.closure(next)
    }

    fn accepts(&self, states: &[usize]) -> bool {
        states.contains(&self.components.len())
    }
}

/// Match one component against a pattern with `*` and `?`.
fn glob(pattern: &str, text: &str) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = (pattern.chars().collect(), text.chars().collect());
    let (mut pi, mut ti) = (0, 0);
    let (mut star, mut mark) = (None, 0);
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) && p[pi] != '*' {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some(pi);
            mark = ti;
            pi += 1;
        } else if let Some(s) = star {
            pi = s + 1;
            mark += 1;
            ti = mark;
        } else {
            return false;
        }
    }
    while pi < p.len() && p[pi] == '*' {
        pi += 1;
    }
    pi == p.len()
}

/// Where to resume a search: the first entry to look at, as a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchCursor(pub RepoPath);

impl SearchCursor {
    pub fn to_bytes(&self) -> Vec<u8> {
        self.0.as_str().as_bytes().to_vec()
    }

    pub fn from_bytes(bytes: &[u8]) -> Result<Self, ServerError> {
        let text = std::str::from_utf8(bytes).map_err(|_| ServerError::BadCursor)?;
        RepoPath::new(text)
            .map(Self)
            .map_err(|_| ServerError::BadCursor)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SearchPage {
    pub files: Vec<(RepoPath, FileEntry)>,
    /// Where to continue, or `None` when the tree is exhausted. A page can be
    /// empty with a cursor: the call reached its scan limit first.
    pub next: Option<SearchCursor>,
    /// Tree entries visited, files and directories.
    pub scanned: usize,
}

struct Walk<'a, B, M> {
    server: &'a Server<B, M>,
    repo: &'a RepoId,
    pattern: &'a PathPattern,
    limit: usize,
    budget: usize,
    scanned: usize,
    files: Vec<(RepoPath, FileEntry)>,
    stopped_at: Option<RepoPath>,
}

impl<B: BlobStore, M: MetaStore> Walk<'_, B, M> {
    /// Visit a directory. `resume` is the part of the cursor path below it,
    /// if the cursor lies in this directory. Returns `false` once stopped.
    fn directory(
        &mut self,
        tree: &TreeId,
        prefix: &str,
        states: &[usize],
        resume: Option<&[&str]>,
    ) -> Result<bool, ServerError> {
        let loaded = self.server.load_tree(self.repo, tree)?;
        for (name, entry) in loaded.iter() {
            let resume_here = match resume {
                Some([first, rest @ ..]) => {
                    if name.as_str() < *first {
                        continue;
                    }
                    (name.as_str() == *first).then_some(rest)
                }
                _ => None,
            };
            let path = format!("{prefix}{name}");
            // Stop before visiting this entry if the page is full or the
            // budget is spent: the cursor is this entry.
            let at_start = resume_here.is_none_or(<[&str]>::is_empty);
            if at_start && (self.files.len() >= self.limit || self.scanned >= self.budget) {
                self.stopped_at = RepoPath::new(&path).ok();
                return Ok(false);
            }
            match entry {
                TreeEntry::File { blob, mode } => {
                    self.scanned += 1;
                    let next = self.pattern.step(states, name.as_str());
                    if self.pattern.accepts(&next)
                        && let Ok(p) = RepoPath::new(&path)
                    {
                        self.files.push((
                            p,
                            FileEntry {
                                blob: *blob,
                                mode: *mode,
                            },
                        ));
                    }
                }
                TreeEntry::Dir(sub) => {
                    if at_start {
                        self.scanned += 1;
                    }
                    let next = self.pattern.step(states, name.as_str());
                    if next.is_empty() {
                        continue;
                    }
                    if !self.directory(sub, &format!("{path}/"), &next, resume_here)? {
                        return Ok(false);
                    }
                }
            }
        }
        Ok(true)
    }
}

impl<B: BlobStore, M: MetaStore> Server<B, M> {
    /// Files at changeset `id` whose paths match `pattern`, in tree order.
    /// Resumes at `cursor` when given. `limit` is capped by the server's page
    /// limit and is at least 1.
    pub fn search_paths(
        &self,
        repo: &RepoId,
        id: &ChangesetId,
        pattern: &PathPattern,
        cursor: Option<&SearchCursor>,
        limit: usize,
    ) -> Result<SearchPage, ServerError> {
        let root = self.tree_at(repo, id)?;
        let resume: Option<Vec<&str>> = cursor.map(|c| c.0.components().collect());
        let mut walk = Walk {
            server: self,
            repo,
            pattern,
            limit: limit.clamp(1, self.limits().max_history_page.max(1)),
            budget: self.limits().max_search_scan.max(1),
            scanned: 0,
            files: Vec::new(),
            stopped_at: None,
        };
        let start = pattern.start();
        walk.directory(&root, "", &start, resume.as_deref())?;
        Ok(SearchPage {
            files: walk.files,
            next: walk.stopped_at.map(SearchCursor),
            scanned: walk.scanned,
        })
    }
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::InMemoryServer;
    use crate::testutil::*;

    fn pat(p: &str) -> PathPattern {
        PathPattern::new(p, false).unwrap()
    }

    fn all(
        server: &InMemoryServer,
        at: &ChangesetId,
        pattern: &PathPattern,
        limit: usize,
    ) -> Vec<String> {
        let mut out = Vec::new();
        let mut cursor = None;
        for _ in 0..100_000 {
            let page = server
                .search_paths(&repo(), at, pattern, cursor.as_ref(), limit)
                .unwrap();
            out.extend(page.files.iter().map(|(p, _)| p.to_string()));
            match page.next {
                Some(next) => cursor = Some(next),
                None => return out,
            }
        }
        panic!("paging did not end");
    }

    fn sample(server: &InMemoryServer) -> ChangesetId {
        make(
            server,
            &[],
            &[
                ("README.md", "r"),
                ("Cargo.toml", "c"),
                ("src/lib.rs", "l"),
                ("src/main.rs", "m"),
                ("src/util/mod.rs", "u"),
                ("src/util/strings.rs", "s"),
                ("src/util/deep/er/mod.rs", "d"),
                ("docs/guide.md", "g"),
                ("docs/api/index.md", "i"),
                ("tests/it.rs", "t"),
                ("a.b/c", "x"),
            ],
            &[],
            "tree",
        )
    }

    #[test]
    fn globs_match_one_component() {
        for (p, t, expected) in [
            ("*.rs", "main.rs", true),
            ("*.rs", "main.rsx", false),
            ("m?in.rs", "main.rs", true),
            ("m?in.rs", "min.rs", false),
            ("*", "anything", true),
            ("*", "", true),
            ("a*b*c", "aXXbYYc", true),
            ("a*b*c", "aXXbYY", false),
            ("**", "x", true),
            ("exact", "exact", true),
            ("exact", "Exact", false),
            ("*é*", "café", true),
        ] {
            assert_eq!(glob(p, t), expected, "{p} vs {t}");
        }
    }

    #[test]
    fn patterns_find_the_expected_files() {
        let server = InMemoryServer::in_memory();
        let c = sample(&server);
        let found = |p: &str| all(&server, &c, &pat(p), 100);

        assert_eq!(
            found("*.rs"),
            [
                "src/lib.rs",
                "src/main.rs",
                "src/util/deep/er/mod.rs",
                "src/util/mod.rs",
                "src/util/strings.rs",
                "tests/it.rs"
            ]
        );
        assert_eq!(
            found("mod.rs"),
            ["src/util/deep/er/mod.rs", "src/util/mod.rs"],
            "no slash: any depth"
        );
        assert_eq!(
            found("src/*.rs"),
            ["src/lib.rs", "src/main.rs"],
            "one level only"
        );
        assert_eq!(
            found("src/**/mod.rs"),
            ["src/util/deep/er/mod.rs", "src/util/mod.rs"]
        );
        assert_eq!(found("src/**/*.rs").len(), 5);
        assert_eq!(found("docs/**"), ["docs/api/index.md", "docs/guide.md"]);
        assert_eq!(found("**/index.md"), ["docs/api/index.md"]);
        assert_eq!(found("README.md"), ["README.md"]);
        assert_eq!(found("**"), found("**/**"));
        assert_eq!(found("**").len(), 11);
        assert_eq!(found("nothing*"), Vec::<String>::new());
        assert_eq!(
            found("src/util"),
            Vec::<String>::new(),
            "a directory is not a file"
        );
        assert_eq!(found("a.b/c"), ["a.b/c"]);
        assert_eq!(found("a.b/*"), ["a.b/c"]);
    }

    #[test]
    fn case_can_be_ignored() {
        let server = InMemoryServer::in_memory();
        let c = sample(&server);
        let loose = PathPattern::new("readme.MD", true).unwrap();
        assert_eq!(all(&server, &c, &loose, 10), ["README.md"]);
        assert_eq!(
            all(&server, &c, &pat("readme.MD"), 10),
            Vec::<String>::new()
        );
        let loose = PathPattern::new("SRC/**/MOD.RS", true).unwrap();
        assert_eq!(all(&server, &c, &loose, 10).len(), 2);
    }

    #[test]
    fn bad_patterns_are_rejected() {
        for bad in ["", "a//b", "/a", "a/", "a/../b", "a\0b", ".."] {
            assert!(PathPattern::new(bad, false).is_err(), "{bad:?}");
        }
        assert!(matches!(
            PathPattern::new(&"x".repeat(5000), false),
            Err(PatternError::TooLong(5000))
        ));
        assert!(
            PathPattern::new("a/./b", false).is_ok(),
            "a dot is just a name that matches nothing"
        );
    }

    #[test]
    fn paging_gives_the_same_list_at_any_page_size() {
        let server = InMemoryServer::in_memory();
        let c = sample(&server);
        for p in ["*", "**/*.rs", "src/**", "*.md"] {
            let whole = all(&server, &c, &pat(p), 1000);
            for limit in 1..=5 {
                assert_eq!(all(&server, &c, &pat(p), limit), whole, "{p} at {limit}");
            }
        }
    }

    #[test]
    fn directories_that_cannot_match_are_not_entered() {
        let server = InMemoryServer::in_memory();
        // A wide, deep tree where only one directory matters.
        let mut files: Vec<(String, String)> = Vec::new();
        for d in 0..40 {
            for f in 0..25 {
                files.push((format!("d{d:02}/sub/file{f}.txt"), format!("{d}-{f}")));
            }
        }
        files.push(("target/needle.txt".into(), "n".into()));
        let refs: Vec<(&str, &str)> = files
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .collect();
        let c = make(&server, &[], &refs, &[], "wide");
        let page = server
            .search_paths(&repo(), &c, &pat("target/*.txt"), None, 10)
            .unwrap();
        assert_eq!(page.files.len(), 1);
        // The 41 top-level entries are looked at, and nothing inside the 40
        // directories that cannot match.
        assert!(page.scanned <= 43, "visited {} entries", page.scanned);
        // Unanchored, it has to look everywhere.
        let everywhere = server
            .search_paths(&repo(), &c, &pat("needle.txt"), None, 10)
            .unwrap();
        assert_eq!(everywhere.files.len(), 1);
        assert!(everywhere.scanned > 1000);
    }

    #[test]
    fn the_scan_limit_returns_a_cursor_that_continues() {
        let server = InMemoryServer::in_memory().with_limits(crate::Limits {
            max_search_scan: 7,
            ..crate::Limits::default()
        });
        let c = sample(&server);
        let first = server
            .search_paths(&repo(), &c, &pat("**/mod.rs"), None, 100)
            .unwrap();
        assert!(first.next.is_some());
        assert!(first.scanned <= 7);
        assert_eq!(
            all(&server, &c, &pat("**/mod.rs"), 100),
            ["src/util/deep/er/mod.rs", "src/util/mod.rs"]
        );
    }

    #[test]
    fn cursors_round_trip_and_garbage_is_refused() {
        let c = SearchCursor(path("a/b/c"));
        assert_eq!(SearchCursor::from_bytes(&c.to_bytes()).unwrap(), c);
        for bad in [&b""[..], b"/a", b"a//b", b"\xff\xfe", b"a/../b"] {
            assert!(SearchCursor::from_bytes(bad).is_err(), "{bad:?}");
        }
        // A cursor into a path that does not exist just resumes from where
        // that path would be.
        let server = InMemoryServer::in_memory();
        let at = sample(&server);
        let stray = SearchCursor(path("src/zzz/nowhere"));
        let page = server
            .search_paths(&repo(), &at, &pat("**"), Some(&stray), 100)
            .unwrap();
        assert_eq!(
            page.files
                .iter()
                .map(|(p, _)| p.to_string())
                .collect::<Vec<_>>(),
            ["tests/it.rs"]
        );
    }

    #[test]
    fn an_unknown_changeset_is_an_error() {
        let server = InMemoryServer::in_memory();
        assert!(matches!(
            server.search_paths(
                &repo(),
                &ChangesetId::from_bytes([2; 32]),
                &pat("*"),
                None,
                10
            ),
            Err(ServerError::MissingChangeset(_))
        ));
    }

    // ---- against a naive matcher ----

    /// Match a whole path with a plain recursive matcher over components.
    fn naive(pattern: &[String], path: &[&str]) -> bool {
        match pattern.split_first() {
            None => path.is_empty(),
            Some((p, rest)) if p == "**" => (0..=path.len()).any(|skip| naive(rest, &path[skip..])),
            Some((p, rest)) => match path.split_first() {
                Some((c, tail)) => glob_naive(p, c) && naive(rest, tail),
                None => false,
            },
        }
    }

    fn glob_naive(p: &str, t: &str) -> bool {
        fn go(p: &[char], t: &[char]) -> bool {
            match p.split_first() {
                None => t.is_empty(),
                Some(('*', rest)) => (0..=t.len()).any(|i| go(rest, &t[i..])),
                Some((c, rest)) => t
                    .split_first()
                    .is_some_and(|(x, tail)| (*c == '?' || c == x) && go(rest, tail)),
            }
        }
        go(
            &p.chars().collect::<Vec<_>>(),
            &t.chars().collect::<Vec<_>>(),
        )
    }

    fn component() -> impl Strategy<Value = String> {
        prop::sample::select(vec!["a", "b", "ab", "ba", "c.rs", "a.rs", "b.txt", "x"])
            .prop_map(String::from)
    }

    fn pattern_component() -> impl Strategy<Value = String> {
        prop::sample::select(vec![
            "a", "b", "*", "?", "a*", "*b", "*.rs", "?.rs", "**", "x", "*a*",
        ])
        .prop_map(String::from)
    }

    proptest! {
        #![proptest_config(ProptestConfig::with_cases(60))]

        #[test]
        fn search_agrees_with_a_naive_matcher(
            paths in prop::collection::btree_set(prop::collection::vec(component(), 1..4), 1..14),
            pattern in prop::collection::vec(pattern_component(), 1..4),
            limit in 1usize..5,
        ) {
            // A path cannot be both a file and a directory.
            let paths: Vec<Vec<String>> = paths.into_iter().collect();
            let file_paths: Vec<Vec<String>> = paths.iter().filter(|p| {
                !paths.iter().any(|q| q.len() > p.len() && q[..p.len()] == p[..])
            }).cloned().collect();
            prop_assume!(!file_paths.is_empty());
            let server = InMemoryServer::in_memory();
            let joined: Vec<String> = file_paths.iter().map(|p| p.join("/")).collect();
            let files: Vec<(&str, &str)> = joined.iter().map(|p| (p.as_str(), "x")).collect();
            // Files that are a prefix of another's directory were removed above,
            // but a file may still collide with a directory made by another.
            let Ok(created) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| make(&server, &[], &files, &[], "t"))) else {
                return Ok(());
            };

            let text = pattern.join("/");
            let compiled = PathPattern::new(&text, false).unwrap();
            let mut effective = pattern.clone();
            if effective.len() == 1 && effective[0] != "**" {
                effective.insert(0, "**".into());
            }
            let mut expected: Vec<String> = file_paths
                .iter()
                .filter(|p| naive(&effective, &p.iter().map(String::as_str).collect::<Vec<_>>()))
                .map(|p| p.join("/"))
                .collect();
            // Tree order compares components, which for these names is the
            // order of the component lists.
            let mut keyed: Vec<(Vec<String>, String)> = expected.drain(..).map(|s| (s.split('/').map(String::from).collect(), s)).collect();
            keyed.sort();
            let expected: Vec<String> = keyed.into_iter().map(|(_, s)| s).collect();

            prop_assert_eq!(all(&server, &created, &compiled, 1000), expected.clone());
            prop_assert_eq!(all(&server, &created, &compiled, limit), expected);
        }
    }
}
