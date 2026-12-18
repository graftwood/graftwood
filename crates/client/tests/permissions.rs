//! Per-directory permissions, enforced on every read and write path
//! (task 7.2, ADR 0048), against a real server over the network.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use graftwood_access::PolicyFile;
use graftwood_client::{Client, ClientError, Options};
use graftwood_core::{
    BlobId, Change, ChangesetId, FileMode, RefName, RepoId, RepoPath, TreeEntry, TreeId,
};
use graftwood_proto::ObjectService;
use graftwood_proto::wire::{ErrorCode, Request, Response};
use graftwood_proto::{HistoryMode, MoveMode, NewChangeset};
use graftwood_server::InMemoryServer;
use graftwood_server::access::Guarded;
use graftwood_server::net::{Kind, Listener, NetConfig, TokenAuth, issue_to_file, serve};
use tokio::sync::oneshot;

fn repo() -> RepoId {
    RepoId::new("mono").unwrap()
}

fn path(p: &str) -> RepoPath {
    RepoPath::new(p).unwrap()
}

const POLICY: &str = r#"
    [[rule]]
    who = ["person:root"]
    allow = ["read", "write", "admin"]

    [[rule]]
    who = ["person:alice"]
    allow = ["read"]
    [[rule]]
    who = ["person:alice"]
    path = "services/payments"
    allow = ["write"]

    [[rule]]
    who = ["person:mallory"]
    allow = ["read"]
    [[rule]]
    who = ["person:mallory"]
    path = "services/payments/secrets"
    deny = ["read"]
    [[rule]]
    who = ["person:mallory"]
    path = "services/api"
    allow = ["write"]

    [[rule]]
    who = ["person:dave"]
    path = "services/api"
    allow = ["read"]

    [[rule]]
    who = ["kind:service"]
    allow = ["read"]
"#;

struct World {
    addr: SocketAddr,
    tokens: HashMap<&'static str, String>,
    server: Arc<InMemoryServer>,
    revisions: [ChangesetId; 3],
    policy_path: std::path::PathBuf,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    _dir: tempfile::TempDir,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = self.stop.take().map(|s| s.send(()));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn files(server: &InMemoryServer, files: &[(&str, &str)]) -> Vec<Change> {
    files
        .iter()
        .map(|(p, c)| Change::Upsert {
            path: path(p),
            blob: server.upload_blob(&repo(), c.as_bytes().to_vec()).unwrap(),
            mode: FileMode::Regular,
        })
        .collect()
}

fn commit(
    server: &InMemoryServer,
    parents: &[ChangesetId],
    changes: Vec<Change>,
    msg: &str,
) -> ChangesetId {
    server
        .create_changeset(
            &repo(),
            NewChangeset {
                parents: parents.to_vec(),
                changes,
                author: "seed".into(),
                message: msg.into(),
                timestamp_secs: 1,
            },
        )
        .unwrap()
        .id
}

impl World {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let server = Arc::new(InMemoryServer::in_memory());
        let c1 = commit(
            &server,
            &[],
            files(
                &server,
                &[
                    ("README.md", "readme"),
                    ("services/api/main.rs", "api"),
                    ("services/api/copy.md", "readme"),
                    ("services/payments/pay.rs", "pay"),
                    ("services/payments/secrets/key.pem", "KEY"),
                    ("docs/guide.md", "guide"),
                ],
            ),
            "1",
        );
        let c2 = commit(
            &server,
            &[c1],
            files(
                &server,
                &[
                    ("services/payments/secrets/key.pem", "KEY2"),
                    ("README.md", "readme2"),
                ],
            ),
            "2: touches the secrets and the readme",
        );
        let c3 = commit(
            &server,
            &[c2],
            files(&server, &[("docs/guide.md", "guide2")]),
            "3: docs only",
        );
        server
            .move_ref(
                &repo(),
                &RefName::new("main").unwrap(),
                None,
                c3,
                MoveMode::FastForwardOnly,
            )
            .unwrap();

        let tokens_path = dir.path().join("tokens");
        let mut tokens = HashMap::new();
        for (name, kind) in [
            ("root", Kind::Person),
            ("alice", Kind::Person),
            ("mallory", Kind::Person),
            ("dave", Kind::Person),
            ("eve", Kind::Person),
            ("cache", Kind::Service),
        ] {
            tokens.insert(name, issue_to_file(&tokens_path, name, kind, None).unwrap());
        }
        let policy_path = dir.path().join("policy.toml");
        std::fs::write(&policy_path, POLICY).unwrap();

        let auth = Arc::new(TokenAuth::open(&tokens_path).unwrap());
        let policy = Arc::new(PolicyFile::open_with(&policy_path, Duration::ZERO).unwrap());
        let guarded = Arc::new(Guarded::new(Arc::clone(&server), policy));
        let (tx, rx) = oneshot::channel::<()>();
        let (ready, ready_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(async move {
                    let l = Listener::tcp("127.0.0.1:0").await.unwrap();
                    ready.send(l.local_addr().unwrap()).unwrap();
                    serve(vec![l], guarded, NetConfig::default(), auth, async {
                        let _ = rx.await;
                    })
                    .await;
                });
        });
        World {
            addr: ready_rx.recv().unwrap(),
            tokens,
            server,
            revisions: [c1, c2, c3],
            policy_path,
            stop: Some(tx),
            thread: Some(thread),
            _dir: dir,
        }
    }

    fn as_(&self, who: &str) -> Client {
        Client::connect_tcp(
            self.addr,
            &Options {
                credentials: self.tokens[who].as_bytes().to_vec(),
                ..Options::default()
            },
        )
        .unwrap()
    }

    fn root_tree(&self, id: &ChangesetId) -> TreeId {
        self.server.get_root_tree(&repo(), id).unwrap().unwrap()
    }

    /// The tree of a directory in a revision, found by walking the real one.
    fn dir(&self, rev: &ChangesetId, dir: &str) -> TreeId {
        let mut id = self.root_tree(rev);
        for name in dir.split('/').filter(|n| !n.is_empty()) {
            let tree = self.server.get_tree(&repo(), &id).unwrap().unwrap();
            id = match tree.get(name).unwrap() {
                TreeEntry::Dir(d) => *d,
                other => panic!("{name} is {other:?}"),
            };
        }
        id
    }
}

fn is_forbidden<T>(result: &Result<T, ClientError>) -> bool {
    matches!(result, Err(ClientError::Server(e)) if e.code == ErrorCode::Forbidden)
}

fn ask(client: &mut Client, request: Request) -> Result<Response, ClientError> {
    client.call(request)
}

fn blob(content: &str) -> Request {
    Request::GetBlob {
        repo: repo(),
        id: BlobId::of(content.as_bytes()),
    }
}

#[test]
fn someone_with_no_rule_gets_nothing_from_anything() {
    let w = World::new();
    let mut eve = w.as_("eve");
    for request in [
        blob("readme"),
        Request::ListRefs { repo: repo() },
        Request::GetRef {
            repo: repo(),
            name: RefName::new("main").unwrap(),
        },
        Request::GetRootTree {
            repo: repo(),
            changeset: w.revisions[2],
        },
        Request::GetChangeset {
            repo: repo(),
            id: w.revisions[2],
        },
        Request::IsLanded {
            repo: repo(),
            id: w.revisions[2],
        },
        Request::MissingBlobs {
            repo: repo(),
            ids: vec![],
        },
    ] {
        let result = ask(&mut eve, request);
        assert!(is_forbidden(&result), "{result:?}");
    }
    // A ping needs no permission, and a repository nobody has rules for is the same.
    eve.ping().unwrap();
}

#[test]
fn reading_by_id_follows_the_paths_an_object_has_been_put_at() {
    let w = World::new();
    let [c1, ..] = w.revisions;
    // Mallory may read everything but the secrets directory.
    let mut m = w.as_("mallory");
    assert!(ask(&mut m, blob("readme")).is_ok());
    assert!(ask(&mut m, blob("pay")).is_ok());
    assert!(is_forbidden(&ask(&mut m, blob("KEY"))));
    assert!(is_forbidden(&ask(&mut m, blob("KEY2"))));
    let secrets = w.dir(&c1, "services/payments/secrets");
    assert!(is_forbidden(&ask(
        &mut m,
        Request::GetTree {
            repo: repo(),
            id: secrets
        }
    )));
    let payments = w.dir(&c1, "services/payments");
    assert!(
        ask(
            &mut m,
            Request::GetTree {
                repo: repo(),
                id: payments
            }
        )
        .is_ok()
    );
    // An unknown ID is refused too, so refusals say nothing about what exists.
    assert!(is_forbidden(&ask(
        &mut m,
        Request::GetTree {
            repo: repo(),
            id: TreeId::from_bytes([9; 32])
        }
    )));

    // Alice reads all of it, and so does a service identity (a cache).
    for who in ["alice", "cache", "root"] {
        let mut c = w.as_(who);
        assert!(ask(&mut c, blob("KEY")).is_ok(), "{who}");
        assert!(
            ask(
                &mut c,
                Request::GetTree {
                    repo: repo(),
                    id: secrets
                }
            )
            .is_ok(),
            "{who}"
        );
    }
}

#[test]
fn someone_who_may_read_one_directory_reads_that_and_the_way_to_it() {
    let w = World::new();
    let [c1, ..] = w.revisions;
    let mut dave = w.as_("dave");
    assert!(
        ask(
            &mut dave,
            Request::GetRootTree {
                repo: repo(),
                changeset: c1
            }
        )
        .is_ok()
    );
    // The directories on the way can be listed, and what is in services/api read.
    for dir in ["", "services", "services/api"] {
        let id = w.dir(&c1, dir);
        assert!(
            ask(&mut dave, Request::GetTree { repo: repo(), id }).is_ok(),
            "{dir:?}"
        );
    }
    assert!(ask(&mut dave, blob("api")).is_ok());
    // Siblings are not readable, and neither are their trees.
    assert!(is_forbidden(&ask(&mut dave, blob("pay"))));
    assert!(is_forbidden(&ask(&mut dave, blob("guide"))));
    for dir in ["docs", "services/payments", "services/payments/secrets"] {
        let id = w.dir(&c1, dir);
        assert!(
            is_forbidden(&ask(&mut dave, Request::GetTree { repo: repo(), id })),
            "{dir}"
        );
    }
    // The same bytes are readable through the other place they were put.
    assert!(is_forbidden(&ask(&mut w.as_("eve"), blob("readme"))));
    assert!(
        ask(&mut dave, blob("readme")).is_ok(),
        "README's bytes are also services/api/copy.md"
    );
}

#[test]
fn a_changeset_is_readable_only_when_every_path_in_it_is() {
    let w = World::new();
    let [c1, c2, c3] = w.revisions;
    let mut m = w.as_("mallory");
    assert!(is_forbidden(&ask(
        &mut m,
        Request::GetChangeset {
            repo: repo(),
            id: c1
        }
    )));
    assert!(is_forbidden(&ask(
        &mut m,
        Request::GetChangeset {
            repo: repo(),
            id: c2
        }
    )));
    assert!(
        ask(
            &mut m,
            Request::GetChangeset {
                repo: repo(),
                id: c3
            }
        )
        .is_ok()
    );
    assert!(
        ask(
            &mut w.as_("alice"),
            Request::GetChangeset {
                repo: repo(),
                id: c2
            }
        )
        .is_ok()
    );
}

#[test]
fn queries_leave_out_what_the_caller_may_not_see() {
    let w = World::new();
    let [c1, c2, c3] = w.revisions;
    let mut m = w.as_("mallory");

    // History skips the changesets that touch the secrets.
    let history = |client: &mut Client| match ask(
        client,
        Request::History {
            repo: repo(),
            start: c3,
            mode: HistoryMode::FirstParent,
            cursor: None,
            limit: 100,
        },
    )
    .unwrap()
    {
        Response::History(page) => page.entries.into_iter().map(|e| e.id).collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert_eq!(history(&mut m), vec![c3]);
    assert_eq!(history(&mut w.as_("alice")), vec![c3, c2, c1]);

    // A diff shows only the paths they may read.
    let diff = |client: &mut Client| match ask(
        client,
        Request::DiffChangesets {
            repo: repo(),
            from: c1,
            to: c2,
        },
    )
    .unwrap()
    {
        Response::Diff(entries) => entries
            .iter()
            .map(|e| e.path().to_string())
            .collect::<Vec<_>>(),
        other => panic!("{other:?}"),
    };
    assert_eq!(diff(&mut m), vec!["README.md"]);
    assert_eq!(
        diff(&mut w.as_("alice")),
        vec!["README.md", "services/payments/secrets/key.pem"]
    );

    // A search finds the file only for someone who may read it.
    let search = |client: &mut Client| match ask(
        client,
        Request::SearchPaths {
            repo: repo(),
            changeset: c3,
            pattern: "**/*.pem".into(),
            case_insensitive: false,
            cursor: None,
            limit: 100,
        },
    )
    .unwrap()
    {
        Response::Search(page) => page.files.len(),
        other => panic!("{other:?}"),
    };
    assert_eq!((search(&mut m), search(&mut w.as_("alice"))), (0, 1));

    // Blame and path history name the path, so they are refused outright.
    let key = path("services/payments/secrets/key.pem");
    assert!(is_forbidden(&ask(
        &mut m,
        Request::Blame {
            repo: repo(),
            changeset: c3,
            path: key.clone()
        }
    )));
    assert!(is_forbidden(&ask(
        &mut m,
        Request::PathHistory {
            repo: repo(),
            start: c3,
            path: key.clone(),
            cursor: None,
            limit: 10
        }
    )));
    assert!(
        ask(
            &mut w.as_("alice"),
            Request::Blame {
                repo: repo(),
                changeset: c3,
                path: key
            }
        )
        .is_ok()
    );
    assert!(
        ask(
            &mut m,
            Request::Blame {
                repo: repo(),
                changeset: c3,
                path: path("README.md")
            }
        )
        .is_ok()
    );
}

fn create(
    client: &mut Client,
    parent: ChangesetId,
    changes: Vec<Change>,
) -> Result<Response, ClientError> {
    ask(
        client,
        Request::CreateChangeset {
            repo: repo(),
            new: NewChangeset {
                parents: vec![parent],
                changes,
                author: "t".into(),
                message: "m".into(),
                timestamp_secs: 2,
            },
        },
    )
}

fn upsert(client: &mut Client, p: &str, content: &str) -> Change {
    Change::Upsert {
        path: path(p),
        blob: client.upload_blob(&repo(), content.as_bytes()).unwrap(),
        mode: FileMode::Regular,
    }
}

#[test]
fn only_a_full_reader_may_export() {
    let w = World::new();
    assert!(w.as_("root").can_read_all(&repo()).unwrap());
    assert!(!w.as_("mallory").can_read_all(&repo()).unwrap());
    assert!(!w.as_("dave").can_read_all(&repo()).unwrap());
}

#[test]
fn writing_needs_write_on_every_path_changed() {
    let w = World::new();
    let [.., c3] = w.revisions;
    let mut alice = w.as_("alice");
    // Alice may write under services/payments, and nowhere else.
    let ok = upsert(&mut alice, "services/payments/pay.rs", "pay2");
    assert!(create(&mut alice, c3, vec![ok.clone()]).is_ok());
    let elsewhere = upsert(&mut alice, "services/api/main.rs", "api2");
    assert!(is_forbidden(&create(
        &mut alice,
        c3,
        vec![elsewhere.clone()]
    )));
    // One bad path refuses the whole changeset, and so does a delete.
    assert!(is_forbidden(&create(&mut alice, c3, vec![ok, elsewhere])));
    assert!(is_forbidden(&create(
        &mut alice,
        c3,
        vec![Change::Delete {
            path: path("docs/guide.md")
        }]
    )));
    // Reading is not writing.
    let mut dave = w.as_("dave");
    let up = dave.upload_blob(&repo(), b"x");
    assert!(is_forbidden(&up.map(|_| ())), "dave has no write anywhere");
    let mut eve = w.as_("eve");
    assert!(is_forbidden(&eve.upload_blob(&repo(), b"x").map(|_| ())));

    // Uploading many is held to the same rule, as a whole.
    assert!(is_forbidden(
        &dave.upload_blobs(&repo(), &[b"x", b"y"]).map(|_| ())
    ));
    assert!(is_forbidden(
        &eve.upload_blobs(&repo(), &[b"x", b"y"]).map(|_| ())
    ));
    let ids = alice
        .upload_blobs(&repo(), &[b"batch one", b"batch two"])
        .unwrap();
    assert_eq!(ids.len(), 2);
    // What alice uploaded can be named by alice and not by someone who may not
    // read it (the same placement as a single upload).
    let change = Change::Upsert {
        path: path("services/payments/batched.rs"),
        blob: ids[0],
        mode: FileMode::Regular,
    };
    assert!(create(&mut alice, c3, vec![change]).is_ok());
}

#[test]
fn a_writer_cannot_read_a_secret_by_putting_it_somewhere_they_can_see() {
    let w = World::new();
    let [.., c3] = w.revisions;
    let mut m = w.as_("mallory");
    // Mallory may write services/api but may not read the secret. They know its
    // hash (a listing showed it), and try to place it where they can read it.
    let leak = Change::Upsert {
        path: path("services/api/leak.txt"),
        blob: BlobId::of(b"KEY2"),
        mode: FileMode::Regular,
    };
    assert!(is_forbidden(&create(&mut m, c3, vec![leak])));
    assert!(
        is_forbidden(&ask(&mut m, blob("KEY2"))),
        "and still cannot read it"
    );
    // Naming what they can already read, or what they uploaded, is fine.
    let readable = Change::Upsert {
        path: path("services/api/readme-copy.md"),
        blob: BlobId::of(b"readme2"),
        mode: FileMode::Regular,
    };
    assert!(create(&mut m, c3, vec![readable]).is_ok());
    let own = upsert(&mut m, "services/api/new.rs", "mine");
    assert!(create(&mut m, c3, vec![own]).is_ok());
    assert!(
        ask(&mut m, blob("mine")).is_ok(),
        "once placed, they can read what they wrote"
    );
}

#[test]
fn refs_move_only_for_admins_and_landing_needs_write_on_what_lands() {
    let w = World::new();
    let [.., c3] = w.revisions;
    let main = RefName::new("main").unwrap();
    let mut alice = w.as_("alice");
    let mv = Request::MoveRef {
        repo: repo(),
        name: main.clone(),
        expected: Some(c3),
        new: c3,
        mode: MoveMode::FastForwardOnly,
    };
    assert!(is_forbidden(&ask(&mut alice, mv.clone())));
    assert!(is_forbidden(&ask(
        &mut alice,
        Request::DeleteRef {
            repo: repo(),
            name: main.clone(),
            expected: c3
        }
    )));
    assert!(ask(&mut w.as_("root"), mv).is_ok());

    // Alice lands work under services/payments, but not work under services/api.
    let good = upsert(&mut alice, "services/payments/pay.rs", "pay3");
    let mine = match create(&mut alice, c3, vec![good]).unwrap() {
        Response::Created(c) => c.id,
        other => panic!("{other:?}"),
    };
    let bad = upsert(&mut w.as_("mallory"), "services/api/main.rs", "api3");
    let theirs = match create(&mut w.as_("mallory"), c3, vec![bad]).unwrap() {
        Response::Created(c) => c.id,
        other => panic!("{other:?}"),
    };
    let land = |id| Request::Land {
        repo: repo(),
        tip: id,
        target: main.clone(),
    };
    assert!(is_forbidden(&ask(&mut alice, land(theirs))));
    assert!(matches!(ask(&mut alice, land(mine)), Ok(Response::Land(_))));
    // Landing on a ref that does not exist is creating it.
    assert!(is_forbidden(&ask(
        &mut alice,
        Request::Land {
            repo: repo(),
            tip: mine,
            target: RefName::new("release/1").unwrap()
        }
    )));
}

#[test]
fn merging_needs_read_and_write_on_everything() {
    let w = World::new();
    let [c1, _, c3] = w.revisions;
    let merge = Request::Merge {
        repo: repo(),
        request: graftwood_proto::MergeRequest {
            ours: c3,
            theirs: c1,
            author: "t".into(),
            message: "m".into(),
            timestamp_secs: 3,
        },
    };
    assert!(is_forbidden(&ask(&mut w.as_("alice"), merge.clone())));
    assert!(is_forbidden(&ask(&mut w.as_("mallory"), merge.clone())));
    assert!(ask(&mut w.as_("root"), merge).is_ok());
}

#[test]
fn a_changed_policy_applies_to_connections_already_open() {
    let w = World::new();
    let mut dave = w.as_("dave");
    assert!(is_forbidden(&ask(&mut dave, blob("guide"))));
    std::fs::write(
        &w.policy_path,
        format!("{POLICY}\n[[rule]]\nwho=[\"person:dave\"]\npath=\"docs\"\nallow=[\"read\"]\n"),
    )
    .unwrap();
    assert!(
        ask(&mut dave, blob("guide")).is_ok(),
        "the new rule applies at once"
    );
    // And a bad edit does not change what is allowed.
    std::fs::write(&w.policy_path, "garbage [").unwrap();
    assert!(ask(&mut dave, blob("guide")).is_ok());
    assert!(is_forbidden(&ask(&mut dave, blob("pay"))));
}

#[test]
fn an_open_server_with_a_policy_treats_everyone_as_anonymous() {
    // A policy with no authentication gives callers no identity, so nothing
    // matches. (The server refuses to start this way; the guard is safe anyway.)
    let server = Arc::new(InMemoryServer::in_memory());
    let dir = tempfile::tempdir().unwrap();
    let path_ = dir.path().join("p.toml");
    std::fs::write(&path_, POLICY).unwrap();
    let guarded = Guarded::new(
        Arc::clone(&server),
        Arc::new(PolicyFile::open(&path_).unwrap()),
    );
    use graftwood_server::net::Handler;
    let reply = guarded.handle(Request::ListRefs { repo: repo() });
    assert_eq!(reply.unwrap_err().code, ErrorCode::Forbidden);
}

#[test]
fn a_sparse_checkout_of_what_you_may_read_works_and_a_full_one_does_not() {
    use graftwood_client::cache::DiskCache;
    use graftwood_client::fetch::{All, Remote, Selector};

    /// Only a path, and the directories on the way to it.
    struct Only(&'static str);
    impl Selector for Only {
        fn wants_dir(&self, p: &str) -> bool {
            let d = p.trim_end_matches('/');
            d.is_empty()
                || self.0 == d
                || self.0.starts_with(&format!("{d}/"))
                || d.starts_with(&format!("{}/", self.0))
        }
        fn wants_file(&self, p: &str) -> bool {
            p == self.0 || p.starts_with(&format!("{}/", self.0))
        }
    }
    let w = World::new();
    let [.., c3] = w.revisions;
    let cache_dir = tempfile::tempdir().unwrap();
    let cache = DiskCache::open(cache_dir.path(), 1 << 20).unwrap();
    let mut dave = w.as_("dave");

    let mut remote = Remote::new(&mut dave, &cache, repo());
    let files = remote.fetch_changeset(&c3, &Only("services/api")).unwrap();
    let names: Vec<String> = files.iter().map(|(p, _)| p.to_string()).collect();
    assert_eq!(names, ["services/api/copy.md", "services/api/main.rs"]);

    // Everything is more than dave may read: the fetch stops with a clear refusal.
    let mut remote = Remote::new(&mut dave, &cache, repo());
    let err = remote.fetch_changeset(&c3, &All).unwrap_err();
    assert!(
        matches!(&err, ClientError::Server(e) if e.code == ErrorCode::Forbidden),
        "{err}"
    );

    // Mallory may read nearly everything, and gets a clear checkout of all but the secrets.
    let mut m = w.as_("mallory");
    let mut remote = Remote::new(&mut m, &cache, repo());
    let files = remote
        .fetch_changeset(&c3, &Only("services/payments/pay.rs"))
        .unwrap();
    assert_eq!(files.len(), 1);
}
