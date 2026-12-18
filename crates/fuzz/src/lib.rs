//! A mutation fuzzer for everything that reads bytes from outside (task 8.8,
//! ADR 0060).
//!
//! Each [`Target`] takes arbitrary bytes and checks what must hold whatever
//! they are: it must not panic or hang, and where the bytes are accepted,
//! the accepted value must encode back to exactly those bytes (so there is
//! only one way to write anything, which the content addressing relies on).
//! Inputs come from mutating a corpus of valid examples (flipping and
//! overwriting bytes, inserting, deleting, truncating, repeating and splicing
//! chunks, planting huge numbers where a count or length would be) and from
//! pure noise, all from a seeded generator, so a failure is replayed by its
//! seed or by the input it saves.
//!
//! It runs on stable Rust with no extra tools, short in `cargo test` and for
//! as long as you like from the command line. The target bodies take plain
//! bytes, so they can be handed to a coverage-guided fuzzer too.

use std::collections::BTreeSet;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use graftwood_core::{
    BlobId, Change, Changeset, FileMode, Name, RefName, RepoId, RepoPath, Tree, frame,
    integrity::open_blob_frame,
};
use graftwood_net::{Handler, Identity};
use graftwood_proto::NewChangeset;
use graftwood_proto::types::{HistoryCursor, PathHistoryCursor, SearchCursor};
use graftwood_proto::wire::samples;
use graftwood_proto::wire::{ClientHello, Request, ServerHello, decode_reply, encode_reply};
use graftwood_server::{InMemoryServer, limits::Limits};

/// A small, fast, seedable generator.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Self {
        Self(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    pub fn next_u64(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    pub fn below(&mut self, n: usize) -> usize {
        if n == 0 {
            0
        } else {
            (self.next_u64() % n as u64) as usize
        }
    }
}

/// What can be fuzzed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Target {
    /// `Request::decode`.
    Request,
    /// `decode_reply`.
    Reply,
    /// Both hellos.
    Hello,
    /// `Changeset::decode`.
    Changeset,
    /// `Tree::decode`.
    Tree,
    /// Blob frames.
    Frame,
    /// Names, paths, ref names and repository names.
    Paths,
    /// The three cursor types.
    Cursors,
    /// Whole requests handled by a populated server.
    Handler,
    /// The same, behind a permission policy, as people with different access.
    Guarded,
}

pub const ALL: [Target; 10] = [
    Target::Request,
    Target::Reply,
    Target::Hello,
    Target::Changeset,
    Target::Tree,
    Target::Frame,
    Target::Paths,
    Target::Cursors,
    Target::Handler,
    Target::Guarded,
];

impl Target {
    pub fn name(self) -> &'static str {
        match self {
            Self::Request => "request",
            Self::Reply => "reply",
            Self::Hello => "hello",
            Self::Changeset => "changeset",
            Self::Tree => "tree",
            Self::Frame => "frame",
            Self::Paths => "paths",
            Self::Cursors => "cursors",
            Self::Handler => "handler",
            Self::Guarded => "guarded",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        ALL.into_iter().find(|t| t.name() == name)
    }

    /// Valid examples to mutate.
    pub fn seeds(self) -> Vec<Vec<u8>> {
        match self {
            Self::Request | Self::Handler | Self::Guarded => samples::requests()
                .iter()
                .enumerate()
                .map(|(i, r)| r.encode(i as u64 + 1))
                .collect(),
            Self::Reply => {
                let mut out: Vec<Vec<u8>> = samples::responses()
                    .into_iter()
                    .enumerate()
                    .map(|(i, r)| encode_reply(i as u64 + 1, &Ok(r)))
                    .collect();
                out.extend(
                    samples::errors()
                        .into_iter()
                        .map(|e| encode_reply(9, &Err(e))),
                );
                out
            }
            Self::Hello => vec![
                ClientHello {
                    versions: vec![1, 2],
                    client: "graftwood-client 0.1.0".into(),
                    credentials: b"gwt_0123".to_vec(),
                }
                .encode(),
                ServerHello::Accepted {
                    version: 2,
                    server: "graftwood-server 0.1.0".into(),
                    max_frame: 1 << 20,
                }
                .encode(),
                ServerHello::Rejected(graftwood_proto::wire::WireError::new(
                    graftwood_proto::wire::ErrorCode::Unauthorized,
                    "no",
                ))
                .encode(),
            ],
            Self::Changeset => vec![samples::changeset().encode()],
            Self::Tree => vec![samples::tree().encode(), Tree::new().encode()],
            Self::Frame => vec![
                frame::encode(b"hello hello hello hello").unwrap(),
                frame::encode(&[7u8; 5000]).unwrap(),
                frame::encode(b"").unwrap(),
            ],
            Self::Paths => [
                "a",
                "src/lib.rs",
                "a/b/c/d.txt",
                "release/1.0",
                "naïve/文件",
                ".gwignore",
            ]
            .iter()
            .map(|s| s.as_bytes().to_vec())
            .collect(),
            Self::Cursors => vec![
                HistoryCursor::new(vec![samples::cid(1), samples::cid(2)]).to_bytes(),
                PathHistoryCursor(samples::cid(3)).to_bytes(),
                SearchCursor(RepoPath::new("src/lib.rs").unwrap()).to_bytes(),
            ],
        }
    }

    /// Whether the bytes are valid for this target, to tell how much of a
    /// run reached past the decoder.
    pub fn accepts(self, data: &[u8]) -> bool {
        match self {
            Self::Request | Self::Handler | Self::Guarded => Request::decode(data).is_ok(),
            Self::Reply => decode_reply(data).is_ok(),
            Self::Hello => ClientHello::decode(data).is_ok() || ServerHello::decode(data).is_ok(),
            Self::Changeset => Changeset::decode(data).is_ok(),
            Self::Tree => Tree::decode(data).is_ok(),
            Self::Frame => frame::decode(data).is_ok(),
            Self::Paths => {
                let text = String::from_utf8_lossy(data);
                RepoPath::new(&text).is_ok()
            }
            Self::Cursors => {
                HistoryCursor::from_bytes(data).is_ok()
                    || PathHistoryCursor::from_bytes(data).is_ok()
                    || SearchCursor::from_bytes(data).is_ok()
            }
        }
    }

    /// Run the target on `data`. `Err` says what property failed; a panic is
    /// a failure too, and is caught by [`run_caught`].
    pub fn run(self, data: &[u8]) -> Result<(), String> {
        match self {
            Self::Request => {
                if let Ok((id, request)) = Request::decode(data)
                    && request.encode(id) != data
                {
                    return Err(format!(
                        "{request:?} decoded but does not encode back to its input"
                    ));
                }
                Ok(())
            }
            Self::Reply => {
                if let Ok((id, reply)) = decode_reply(data)
                    && encode_reply(id, &reply) != data
                {
                    return Err(format!(
                        "{reply:?} decoded but does not encode back to its input"
                    ));
                }
                Ok(())
            }
            Self::Hello => {
                if let Ok(hello) = ClientHello::decode(data)
                    && hello.encode() != data
                {
                    return Err(format!("{hello:?} decoded but does not encode back"));
                }
                if let Ok(hello) = ServerHello::decode(data)
                    && hello.encode() != data
                {
                    return Err(format!("{hello:?} decoded but does not encode back"));
                }
                Ok(())
            }
            Self::Changeset => match Changeset::decode(data) {
                Ok(cs) if cs.encode() != data => {
                    Err("a changeset decoded but does not encode back to its input".into())
                }
                _ => Ok(()),
            },
            Self::Tree => match Tree::decode(data) {
                Ok(tree) if tree.encode() != data => {
                    Err("a tree decoded but does not encode back to its input".into())
                }
                _ => Ok(()),
            },
            Self::Frame => {
                if let Ok(content) = frame::decode(data) {
                    // What a frame holds frames back to something that holds
                    // the same, and opens against exactly its own ID.
                    let again = frame::encode(&content).map_err(|e| e.to_string())?;
                    if frame::decode(&again).map_err(|e| e.to_string())? != content {
                        return Err("a frame's content changed through a round trip".into());
                    }
                    if content.len() <= graftwood_core::MAX_BLOB_SIZE as usize {
                        let id = BlobId::of(&content);
                        if open_blob_frame(&id, data).is_err() {
                            return Err(
                                "a valid frame does not open against its content's ID".into()
                            );
                        }
                    }
                }
                // Against an arbitrary expected ID it must refuse, not panic.
                let _ = open_blob_frame(&BlobId::of(data), data);
                Ok(())
            }
            Self::Paths => {
                let text = String::from_utf8_lossy(data);
                let text = text.as_ref();
                if let Ok(path) = RepoPath::new(text) {
                    if path.as_str() != text {
                        return Err(format!("path {text:?} is stored as {:?}", path.as_str()));
                    }
                    let parts: Vec<&str> = path.components().collect();
                    if parts.is_empty()
                        || parts
                            .iter()
                            .any(|p| p.is_empty() || *p == "." || *p == "..")
                        || parts.join("/") != text
                    {
                        return Err(format!("path {text:?} has bad components {parts:?}"));
                    }
                    for part in &parts {
                        if Name::new(part).is_err() {
                            return Err(format!(
                                "{part:?} is in a valid path but is not a valid name"
                            ));
                        }
                    }
                }
                if let Ok(name) = Name::new(text)
                    && (name.as_str() != text || text.contains('/') || text.contains('\0'))
                {
                    return Err(format!("name {text:?} accepted wrongly"));
                }
                if let Ok(name) = RefName::new(text)
                    && RepoPath::new(name.as_str()).is_err()
                {
                    return Err(format!("ref name {text:?} is not a path"));
                }
                if let Ok(repo) = RepoId::new(text)
                    && (repo.as_str() != text || repo.as_str().contains('/'))
                {
                    return Err(format!("repository name {text:?} accepted wrongly"));
                }
                Ok(())
            }
            Self::Cursors => {
                if let Ok(c) = HistoryCursor::from_bytes(data)
                    && c.to_bytes() != data
                {
                    return Err("a history cursor does not encode back".into());
                }
                if let Ok(c) = PathHistoryCursor::from_bytes(data)
                    && c.to_bytes() != data
                {
                    return Err("a path-history cursor does not encode back".into());
                }
                if let Ok(c) = SearchCursor::from_bytes(data)
                    && c.to_bytes() != data
                {
                    return Err("a search cursor does not encode back".into());
                }
                Ok(())
            }
            Self::Handler => {
                if let Ok((_, request)) = Request::decode(data) {
                    let server = handler_server();
                    // Whatever it asks, it gets an answer, as an anonymous
                    // caller and as a person: success or an error, never a
                    // panic and never a hang.
                    let _ = server.handle_as(&Identity::anonymous(), request);
                }
                Ok(())
            }
            Self::Guarded => {
                if let Ok((_, request)) = Request::decode(data) {
                    let guarded = guarded_server();
                    // A caller with partial access, one with none, and an
                    // administrator: every one gets an answer.
                    for who in [
                        Identity::new("ci", graftwood_net::Kind::Job),
                        Identity::new("stranger", graftwood_net::Kind::Person),
                        Identity::new("root", graftwood_net::Kind::Person),
                    ] {
                        let _ = guarded.handle_as(&who, request.clone());
                    }
                }
                Ok(())
            }
        }
    }
}

fn guarded_server() -> Arc<
    graftwood_server::access::Guarded<
        Arc<graftwood_store::MemoryStore>,
        Arc<graftwood_store::MemoryStore>,
    >,
> {
    thread_local! {
        static GUARDED: Arc<graftwood_server::access::Guarded<Arc<graftwood_store::MemoryStore>, Arc<graftwood_store::MemoryStore>>> = {
            let policy = std::env::temp_dir().join(format!("graftwood-fuzz-policy-{}.toml", std::process::id()));
            std::fs::write(
                &policy,
                r#"
[[rule]]
repo  = "project"
path  = "dir0"
who   = ["job:ci"]
allow = ["read"]

[[rule]]
repo  = "project"
who   = ["person:root"]
allow = ["read", "write", "admin"]
"#,
            )
            .expect("a policy file");
            let policy = Arc::new(graftwood_access::PolicyFile::open(&policy).expect("a valid policy"));
            Arc::new(graftwood_server::access::Guarded::new(Arc::new(build_server()), policy))
        };
    }
    GUARDED.with(Arc::clone)
}

/// A small repository to throw requests at, built once per thread. Short
/// long-poll waits keep a request for updates from stalling a run.
pub fn handler_server() -> Arc<InMemoryServer> {
    thread_local! {
        static SERVER: Arc<InMemoryServer> = Arc::new(build_server());
    }
    SERVER.with(Arc::clone)
}

fn build_server() -> InMemoryServer {
    let server = InMemoryServer::in_memory().with_limits(Limits {
        max_wait: Duration::from_millis(5),
        ..Limits::default()
    });
    let repo = RepoId::new("project").unwrap();
    let mut parent = vec![];
    for i in 0..4u8 {
        let blob = server
            .upload_blob(&repo, format!("content {i}").into_bytes())
            .unwrap();
        let made = server
            .create_changeset(
                &repo,
                NewChangeset {
                    parents: parent.clone(),
                    changes: vec![Change::Upsert {
                        path: RepoPath::new(&format!("dir{}/file{i}.txt", i % 2)).unwrap(),
                        blob,
                        mode: FileMode::Regular,
                    }],
                    author: "fuzz".into(),
                    message: format!("change {i}"),
                    timestamp_secs: 1_700_000_000 + i64::from(i),
                },
            )
            .unwrap();
        parent = vec![made.id];
    }
    let _ = server.land(&repo, &parent[0], &RefName::new("main").unwrap());
    server
}

/// Run a target, turning a panic into a failure.
pub fn run_caught(target: Target, data: &[u8]) -> Result<(), String> {
    match catch_unwind(AssertUnwindSafe(|| target.run(data))) {
        Ok(result) => result,
        Err(payload) => {
            let message = payload
                .downcast_ref::<&str>()
                .map(|s| (*s).to_owned())
                .or_else(|| payload.downcast_ref::<String>().cloned())
                .unwrap_or_else(|| "a panic".into());
            Err(format!("panicked: {message}"))
        }
    }
}

/// One mutation of `input`, using `others` to splice from.
pub fn mutate(rng: &mut Rng, input: &[u8], others: &[Vec<u8>]) -> Vec<u8> {
    let mut data = input.to_vec();
    for _ in 0..1 + rng.below(3) {
        match rng.below(10) {
            0 if !data.is_empty() => {
                let i = rng.below(data.len());
                data[i] ^= 1 << rng.below(8);
            }
            1 if !data.is_empty() => {
                let i = rng.below(data.len());
                data[i] = rng.next_u64() as u8;
            }
            2 => {
                let i = rng.below(data.len() + 1);
                data.insert(i, rng.next_u64() as u8);
            }
            3 if !data.is_empty() => {
                data.remove(rng.below(data.len()));
            }
            4 => {
                let keep = rng.below(data.len() + 1);
                data.truncate(keep);
            }
            5 if !data.is_empty() => {
                // Repeat a chunk.
                let start = rng.below(data.len());
                let end = (start + 1 + rng.below(16)).min(data.len());
                let chunk = data[start..end].to_vec();
                let at = rng.below(data.len() + 1);
                for (k, b) in chunk.into_iter().enumerate() {
                    data.insert(at + k, b);
                }
            }
            6 if !others.is_empty() => {
                // Splice a piece of another example in.
                let other = &others[rng.below(others.len())];
                if !other.is_empty() {
                    let start = rng.below(other.len());
                    let end = (start + 1 + rng.below(24)).min(other.len());
                    let at = rng.below(data.len() + 1);
                    for (k, b) in other[start..end].iter().enumerate() {
                        data.insert(at + k, *b);
                    }
                }
            }
            7 => {
                // Plant a huge number where a count or length might be: a
                // varint of 2^40 or so.
                let at = rng.below(data.len() + 1);
                let big = [0x80u8, 0x80, 0x80, 0x80, 0x80, 0x20];
                for (k, b) in big.into_iter().enumerate() {
                    data.insert(at + k, b);
                }
            }
            8 if !data.is_empty() => {
                let i = rng.below(data.len());
                data[i] = [0x00, 0xff, 0x7f, 0x80][rng.below(4)];
            }
            _ => {
                // Noise.
                let len = rng.below(64);
                data = (0..len).map(|_| rng.next_u64() as u8).collect();
            }
        }
        if data.len() > 1 << 16 {
            data.truncate(1 << 16);
        }
    }
    data
}

/// What a fuzzing run found.
#[derive(Debug, Default)]
pub struct Findings {
    pub runs: u64,
    pub accepted: u64,
    pub failures: Vec<(Target, Vec<u8>, String)>,
}

fn hex(data: &[u8]) -> String {
    data.iter().map(|b| format!("{b:02x}")).collect()
}

impl Findings {
    pub fn describe(&self) -> String {
        self.failures
            .iter()
            .map(|(t, data, why)| {
                format!(
                    "{}: {why}\n  input ({} bytes): {}",
                    t.name(),
                    data.len(),
                    hex(data)
                )
            })
            .collect::<Vec<_>>()
            .join("\n")
    }
}

/// Fuzz one target for `iterations` runs or until `deadline`, whichever is
/// first. Stops at the first failure for each distinct reason.
pub fn fuzz(target: Target, seed: u64, iterations: u64, deadline: Option<Instant>) -> Findings {
    let mut rng = Rng::new(seed);
    let seeds = target.seeds();
    let mut findings = Findings::default();
    let mut reasons: BTreeSet<String> = BTreeSet::new();
    for i in 0..iterations {
        if let Some(deadline) = deadline
            && i % 64 == 0
            && Instant::now() >= deadline
        {
            break;
        }
        let input = match rng.below(20) {
            0 => (0..rng.below(80)).map(|_| rng.next_u64() as u8).collect(),
            _ => {
                let base = &seeds[rng.below(seeds.len())];
                // Sometimes the example itself, to check the good path too.
                if rng.below(8) == 0 {
                    base.clone()
                } else {
                    mutate(&mut rng, base, &seeds)
                }
            }
        };
        findings.runs += 1;
        if target.accepts(&input) {
            findings.accepted += 1;
        }
        match run_caught(target, &input) {
            Ok(()) => {}
            Err(why) => {
                let key = why.chars().take(60).collect::<String>();
                if reasons.insert(key) {
                    findings.failures.push((target, input, why));
                }
            }
        }
        if !findings.failures.is_empty() && findings.failures.len() >= 5 {
            break;
        }
    }
    findings
}

/// The directory of saved inputs that once failed, for a target. Every file
/// in it is replayed by the tests.
pub fn corpus_dir(target: Target) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("corpus")
        .join(target.name())
}

/// Every saved input for a target.
pub fn saved_inputs(target: Target) -> Vec<(PathBuf, Vec<u8>)> {
    let Ok(dir) = std::fs::read_dir(corpus_dir(target)) else {
        return Vec::new();
    };
    let mut out: Vec<_> = dir
        .filter_map(Result::ok)
        .filter(|e| e.path().is_file())
        .filter_map(|e| std::fs::read(e.path()).ok().map(|d| (e.path(), d)))
        .collect();
    out.sort();
    out
}
