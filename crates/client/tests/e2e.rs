//! The client against a real server over real sockets.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpListener};
use std::sync::Arc;
use std::time::Duration;

use graftwood_client::{Client, ClientError, ErrorCode, Options};
use graftwood_core::{Change, FileMode, RefName, RepoId, RepoPath};
use graftwood_proto::wire::{ServerHello, write_frame};
use graftwood_proto::{FileBlame, HistoryMode, LandOutcome, MoveMode, NewChangeset, RefMove};
use graftwood_server::InMemoryServer;
use graftwood_server::net::{AllowAll, Authenticator, Listener, NetConfig, StaticToken, serve};
use tokio::sync::oneshot;

/// A server running on its own thread and runtime.
struct TestServer {
    addr: Option<SocketAddr>,
    socket: Option<std::path::PathBuf>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    _dir: tempfile::TempDir,
}

impl TestServer {
    fn start(auth: Arc<dyn Authenticator>) -> Self {
        Self::start_with(auth, None)
    }

    fn start_with(
        auth: Arc<dyn Authenticator>,
        tls: Option<(std::path::PathBuf, std::path::PathBuf)>,
    ) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("s.sock");
        let (tx, rx) = oneshot::channel::<()>();
        let (ready_tx, ready_rx) = std::sync::mpsc::channel();
        let sock = socket.clone();
        let thread = std::thread::spawn(move || {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(async move {
                    let mut tcp = Listener::tcp("127.0.0.1:0").await.unwrap();
                    if let Some((cert, key)) = tls {
                        tcp = tcp.with_tls(
                            graftwood_server::net::tls::acceptor_from_pem(&cert, &key).unwrap(),
                        );
                    }
                    ready_tx.send(tcp.local_addr().unwrap()).unwrap();
                    let unix = Listener::unix(&sock).unwrap();
                    let server = Arc::new(InMemoryServer::in_memory());
                    serve(vec![tcp, unix], server, NetConfig::default(), auth, async {
                        let _ = rx.await;
                    })
                    .await;
                });
        });
        let addr = ready_rx.recv().unwrap();
        // The unix listener is created right after the TCP one.
        for _ in 0..100 {
            if socket.exists() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        Self {
            addr: Some(addr),
            socket: Some(socket),
            stop: Some(tx),
            thread: Some(thread),
            _dir: dir,
        }
    }

    fn tcp(&self, options: &Options) -> Result<Client, ClientError> {
        Client::connect_tcp(self.addr.unwrap(), options)
    }
}

impl Drop for TestServer {
    fn drop(&mut self) {
        let _ = self.stop.take().map(|tx| tx.send(()));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn repo() -> RepoId {
    RepoId::new("project").unwrap()
}

fn main_ref() -> RefName {
    RefName::new("main").unwrap()
}

fn new_cs(
    parents: Vec<graftwood_core::ChangesetId>,
    path: &str,
    blob: graftwood_core::BlobId,
    msg: &str,
) -> NewChangeset {
    NewChangeset {
        parents,
        changes: vec![Change::Upsert {
            path: RepoPath::new(path).unwrap(),
            blob,
            mode: FileMode::Regular,
        }],
        author: "client test".into(),
        message: msg.into(),
        timestamp_secs: 1,
    }
}

#[test]
fn the_whole_write_and_read_path_over_tcp_and_a_unix_socket() {
    let server = TestServer::start(Arc::new(AllowAll));
    let options = Options::default();
    let r = repo();

    let mut c = server.tcp(&options).unwrap();
    assert_eq!(c.version, 2);
    c.ping().unwrap();

    let blob = c.upload_blob(&r, b"first file").unwrap();
    assert_eq!(c.missing_blobs(&r, &[blob]).unwrap(), vec![]);
    let a = c
        .create_changeset(&r, new_cs(vec![], "a.txt", blob, "first"))
        .unwrap();
    let LandOutcome::Landed { tip, .. } = c.land(&r, &a.id, &main_ref()).unwrap() else {
        panic!("expected a landing")
    };
    assert_eq!(tip, a.id);

    let blob2 = c.upload_blob(&r, b"second file").unwrap();
    let b = c
        .create_changeset(&r, new_cs(vec![a.id], "b.txt", blob2, "second"))
        .unwrap();
    c.land(&r, &b.id, &main_ref()).unwrap();
    assert_eq!(c.get_ref(&r, &main_ref()).unwrap(), Some(b.id));

    // A second client, over the unix socket, sees the same repository.
    let mut u = Client::connect_unix(server.socket.as_ref().unwrap(), &options).unwrap();
    let history = u
        .history(&r, &b.id, HistoryMode::FirstParent, None, 10)
        .unwrap();
    assert_eq!(
        history.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
        [b.id, a.id]
    );
    assert!(u.is_ancestor(&r, &a.id, &b.id).unwrap());
    assert!(u.is_landed(&r, &a.id).unwrap());
    let root = u.get_root_tree(&r, &b.id).unwrap().unwrap();
    let tree = u.get_tree(&r, &root).unwrap().unwrap();
    assert_eq!(tree.len(), 2);
    assert_eq!(u.get_blob(&r, &blob2).unwrap().unwrap(), b"second file");
    assert_eq!(u.diff_changesets(&r, &a.id, &b.id).unwrap().len(), 1);

    // Refs, including a lost race as an answer.
    let rel = RefName::new("release/1").unwrap();
    assert!(matches!(
        u.move_ref(&r, &rel, None, a.id, MoveMode::FastForwardOnly)
            .unwrap(),
        RefMove::Moved { .. }
    ));
    assert_eq!(
        u.move_ref(&r, &rel, None, b.id, MoveMode::FastForwardOnly)
            .unwrap(),
        RefMove::Mismatch {
            current: Some(a.id)
        }
    );
    assert_eq!(u.list_refs(&r).unwrap().len(), 2);
    let updates = u.ref_updates(&r, 0, 100, Duration::ZERO).unwrap();
    assert_eq!(updates.len(), 3);
}

#[test]
fn errors_arrive_with_their_codes_and_the_connection_stays_usable() {
    let server = TestServer::start(Arc::new(AllowAll));
    let mut c = server.tcp(&Options::default()).unwrap();
    let r = repo();

    let ghost = graftwood_core::ChangesetId::from_bytes([3; 32]);
    let err = c.land(&r, &ghost, &main_ref()).unwrap_err();
    assert_eq!(err.code(), Some(ErrorCode::MissingChangeset));

    let missing = graftwood_core::BlobId::of(b"never uploaded");
    let err = c
        .create_changeset(&r, new_cs(vec![], "f", missing, "x"))
        .unwrap_err();
    assert_eq!(err.code(), Some(ErrorCode::MissingBlob));

    assert_eq!(c.get_blob(&r, &missing).unwrap(), None);
    c.ping().unwrap();
}

#[test]
fn credentials_are_checked() {
    let server = TestServer::start(Arc::new(StaticToken::new("sesame")));

    let err = server.tcp(&Options::default()).err().unwrap();
    assert_eq!(err.code(), Some(ErrorCode::Unauthorized));

    let options = Options {
        credentials: b"sesame".to_vec(),
        ..Options::default()
    };
    server.tcp(&options).unwrap().ping().unwrap();
}

#[test]
fn a_waiting_subscriber_is_woken_by_a_ref_move() {
    let server = TestServer::start(Arc::new(AllowAll));
    let addr = server.addr.unwrap();
    let r = repo();

    let mut writer = server.tcp(&Options::default()).unwrap();
    let blob = writer.upload_blob(&r, b"x").unwrap();
    let cs = writer
        .create_changeset(&r, new_cs(vec![], "x", blob, "x"))
        .unwrap();

    let r2 = r.clone();
    let waiter = std::thread::spawn(move || {
        let mut c = Client::connect_tcp(addr, &Options::default()).unwrap();
        let started = std::time::Instant::now();
        let updates = c.ref_updates(&r2, 0, 10, Duration::from_secs(10)).unwrap();
        (updates, started.elapsed())
    });
    std::thread::sleep(Duration::from_millis(300));
    writer.land(&r, &cs.id, &main_ref()).unwrap();

    let (updates, waited) = waiter.join().unwrap();
    assert_eq!(updates.len(), 1);
    assert!(
        waited < Duration::from_secs(5),
        "woken early, not after the full wait: {waited:?}"
    );
}

/// A fake server that answers the handshake and then serves the bytes it is
/// given as the reply to the first request.
fn fake_server(reply: Vec<u8>) -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let _ = graftwood_proto::wire::read_frame(&mut s, 1 << 20).unwrap();
        let hello = ServerHello::Accepted {
            version: 1,
            server: "fake".into(),
            max_frame: 1 << 20,
        };
        write_frame(&mut s, &hello.encode()).unwrap();
        let _ = graftwood_proto::wire::read_frame(&mut s, 1 << 20).unwrap();
        write_frame(&mut s, &reply).unwrap();
        let mut sink = Vec::new();
        let _ = s.read_to_end(&mut sink);
        let _ = s.flush();
    });
    addr
}

#[test]
fn a_blob_that_is_not_the_one_asked_for_is_refused() {
    let wanted = graftwood_core::BlobId::of(b"what I asked for");
    let impostor = graftwood_core::frame::encode(b"something else").unwrap();
    let reply = graftwood_proto::wire::encode_reply(
        1,
        &Ok(graftwood_proto::wire::Response::Blob(Some(impostor))),
    );
    let mut c = Client::connect_tcp(fake_server(reply), &Options::default()).unwrap();
    let err = c.get_blob(&repo(), &wanted).unwrap_err();
    assert!(matches!(err, ClientError::Protocol(_)), "{err}");
}

#[test]
fn replies_that_are_garbage_or_for_another_request_are_protocol_errors() {
    let mut c = Client::connect_tcp(fake_server(vec![1, 2, 3]), &Options::default()).unwrap();
    assert!(matches!(c.ping().unwrap_err(), ClientError::Protocol(_)));

    let wrong_id =
        graftwood_proto::wire::encode_reply(99, &Ok(graftwood_proto::wire::Response::Pong));
    let mut c = Client::connect_tcp(fake_server(wrong_id), &Options::default()).unwrap();
    assert!(matches!(c.ping().unwrap_err(), ClientError::Protocol(_)));
}

#[test]
fn a_reply_of_the_wrong_kind_is_a_protocol_error() {
    let reply = graftwood_proto::wire::encode_reply(1, &Ok(graftwood_proto::wire::Response::Pong));
    let mut c = Client::connect_tcp(fake_server(reply), &Options::default()).unwrap();
    let err = c.list_refs(&repo()).unwrap_err();
    assert!(matches!(err, ClientError::Protocol(_)), "{err}");
}

#[test]
fn connecting_to_nothing_is_an_io_error() {
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let err = Client::connect_tcp(("127.0.0.1", port), &Options::default())
        .err()
        .unwrap();
    assert!(matches!(err, ClientError::Io(_)));
}

// ---- TLS ----

struct Pki {
    dir: tempfile::TempDir,
    cert_pem: String,
}

impl Pki {
    fn new(names: &[&str]) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let key = rcgen::generate_simple_self_signed(
            names.iter().map(|n| n.to_string()).collect::<Vec<_>>(),
        )
        .unwrap();
        let cert_pem = key.cert.pem();
        std::fs::write(dir.path().join("cert.pem"), &cert_pem).unwrap();
        std::fs::write(dir.path().join("key.pem"), key.signing_key.serialize_pem()).unwrap();
        Self { dir, cert_pem }
    }

    fn files(&self) -> (std::path::PathBuf, std::path::PathBuf) {
        (
            self.dir.path().join("cert.pem"),
            self.dir.path().join("key.pem"),
        )
    }
}

fn tls_options() -> Options {
    Options {
        timeout: Some(Duration::from_secs(3)),
        ..Options::default()
    }
}

#[test]
fn a_tls_client_can_use_the_server() {
    let pki = Pki::new(&["localhost"]);
    let server = TestServer::start_with(Arc::new(AllowAll), Some(pki.files()));
    let mut c = Client::connect_tls(
        server.addr.unwrap(),
        "localhost",
        pki.cert_pem.as_bytes(),
        &tls_options(),
    )
    .unwrap();
    c.ping().unwrap();
    let r = repo();
    let blob = c.upload_blob(&r, b"over tls").unwrap();
    assert_eq!(c.get_blob(&r, &blob).unwrap().unwrap(), b"over tls");
}

#[test]
fn a_certificate_for_another_name_is_refused() {
    let pki = Pki::new(&["localhost"]);
    let server = TestServer::start_with(Arc::new(AllowAll), Some(pki.files()));
    let err = Client::connect_tls(
        server.addr.unwrap(),
        "elsewhere.example",
        pki.cert_pem.as_bytes(),
        &tls_options(),
    )
    .err()
    .unwrap();
    assert!(matches!(err, ClientError::Io(_)), "{err}");
}

#[test]
fn a_certificate_from_an_untrusted_issuer_is_refused() {
    let server_pki = Pki::new(&["localhost"]);
    let other = Pki::new(&["localhost"]);
    let server = TestServer::start_with(Arc::new(AllowAll), Some(server_pki.files()));
    let err = Client::connect_tls(
        server.addr.unwrap(),
        "localhost",
        other.cert_pem.as_bytes(),
        &tls_options(),
    )
    .err()
    .unwrap();
    assert!(matches!(err, ClientError::Io(_)), "{err}");
}

#[test]
fn a_plain_client_cannot_use_a_tls_server_and_does_not_break_it() {
    let pki = Pki::new(&["localhost"]);
    let server = TestServer::start_with(Arc::new(AllowAll), Some(pki.files()));
    let plain = Options {
        timeout: Some(Duration::from_secs(2)),
        ..Options::default()
    };
    assert!(server.tcp(&plain).is_err());
    // The server is unharmed.
    Client::connect_tls(
        server.addr.unwrap(),
        "localhost",
        pki.cert_pem.as_bytes(),
        &tls_options(),
    )
    .unwrap()
    .ping()
    .unwrap();
}

#[test]
fn a_tls_client_cannot_use_a_plain_server() {
    let pki = Pki::new(&["localhost"]);
    let server = TestServer::start(Arc::new(AllowAll));
    let short = Options {
        timeout: Some(Duration::from_secs(2)),
        ..Options::default()
    };
    assert!(
        Client::connect_tls(
            server.addr.unwrap(),
            "localhost",
            pki.cert_pem.as_bytes(),
            &short
        )
        .is_err()
    );
}

#[test]
fn bad_root_certificates_are_reported() {
    let err = Client::connect_tls("127.0.0.1:1", "localhost", b"", &Options::default())
        .err()
        .unwrap();
    assert!(matches!(err, ClientError::Protocol(_)), "{err}");
}

#[test]
fn a_mismatched_key_is_rejected_when_loading() {
    let a = Pki::new(&["localhost"]);
    let b = Pki::new(&["localhost"]);
    assert!(graftwood_server::net::tls::acceptor_from_pem(&a.files().0, &b.files().1).is_err());
    assert!(
        graftwood_server::net::tls::acceptor_from_pem(
            std::path::Path::new("/nonexistent"),
            &a.files().1
        )
        .is_err()
    );
    let empty = a.dir.path().join("empty.pem");
    std::fs::write(&empty, "").unwrap();
    assert!(graftwood_server::net::tls::acceptor_from_pem(&empty, &a.files().1).is_err());
}

#[test]
fn the_version_two_queries_work_end_to_end() {
    let server = TestServer::start(Arc::new(AllowAll));
    let mut c = server.tcp(&Options::default()).unwrap();
    assert_eq!(c.version, 2);
    let r = repo();
    let text = "alpha\nbeta\ngamma\ndelta\nepsilon\nzeta\neta\ntheta\n";

    let blob_a = c.upload_blob(&r, text.as_bytes()).unwrap();
    let a = c
        .create_changeset(&r, new_cs(vec![], "docs/a.txt", blob_a, "first"))
        .unwrap();
    let blob_b = c
        .upload_blob(&r, format!("{text}iota\n").as_bytes())
        .unwrap();
    let b = c
        .create_changeset(&r, new_cs(vec![a.id], "docs/a.txt", blob_b, "second"))
        .unwrap();
    // Rename it.
    let moved = c
        .create_changeset(
            &r,
            NewChangeset {
                parents: vec![b.id],
                changes: vec![
                    Change::Upsert {
                        path: RepoPath::new("docs/b.txt").unwrap(),
                        blob: blob_b,
                        mode: FileMode::Regular,
                    },
                    Change::Delete {
                        path: RepoPath::new("docs/a.txt").unwrap(),
                    },
                ],
                author: "client test".into(),
                message: "rename".into(),
                timestamp_secs: 1,
            },
        )
        .unwrap();

    let history = c
        .path_history(&r, &b.id, &RepoPath::new("docs/a.txt").unwrap(), None, 10)
        .unwrap();
    assert_eq!(
        history.entries.iter().map(|e| e.id).collect::<Vec<_>>(),
        [b.id, a.id]
    );
    assert!(history.next.is_none());
    let first = c
        .path_history(&r, &b.id, &RepoPath::new("docs").unwrap(), None, 1)
        .unwrap();
    assert_eq!(first.entries.len(), 1);
    assert!(first.next.is_some(), "a directory pages like a file");

    let Some(FileBlame::Lines(runs)) = c
        .blame(&r, &b.id, &RepoPath::new("docs/a.txt").unwrap())
        .unwrap()
    else {
        panic!("line blame")
    };
    assert_eq!(
        runs.iter().map(|x| (x.origin, x.len)).collect::<Vec<_>>(),
        [(a.id, 8), (b.id, 1)]
    );
    assert_eq!(
        c.blame(&r, &b.id, &RepoPath::new("missing").unwrap())
            .unwrap(),
        None
    );

    let copies = c.copies_in(&r, &moved.id).unwrap();
    assert_eq!(copies.len(), 1);
    assert_eq!(copies[0].source.as_str(), "docs/a.txt");

    let found = c
        .search_paths(&r, &moved.id, "*.txt", false, None, 10)
        .unwrap();
    assert_eq!(
        found
            .files
            .iter()
            .map(|(p, _)| p.to_string())
            .collect::<Vec<_>>(),
        ["docs/b.txt"]
    );
    let err = c
        .search_paths(&r, &moved.id, "a//b", false, None, 10)
        .unwrap_err();
    assert_eq!(err.code(), Some(ErrorCode::BadRequest));
    c.ping().unwrap();
}

#[test]
fn a_server_that_speaks_only_version_one_gets_no_version_two_requests() {
    // The fake accepts with version 1 and fails the test if it is sent anything.
    let mut c = Client::connect_tcp(fake_server(vec![]), &Options::default()).unwrap();
    assert_eq!(c.version, 1);
    let id = graftwood_core::ChangesetId::from_bytes([1; 32]);
    let p = RepoPath::new("f").unwrap();
    for err in [
        c.path_history(&repo(), &id, &p, None, 1).err().unwrap(),
        c.blame(&repo(), &id, &p).err().unwrap(),
        c.copies_in(&repo(), &id).err().unwrap(),
        c.search_paths(&repo(), &id, "*", false, None, 1)
            .err()
            .unwrap(),
    ] {
        assert!(
            matches!(&err, ClientError::Protocol(m) if m.contains("version 2")),
            "{err}"
        );
    }
}

#[test]
fn fetching_from_a_real_server_asks_only_for_what_is_missing() {
    use graftwood_client::cache::DiskCache;
    use graftwood_client::fetch::{All, Remote};

    let server = TestServer::start(Arc::new(AllowAll));
    let mut c = server.tcp(&Options::default()).unwrap();
    let r = repo();

    // Version 1: two files in different directories. Version 2 edits one.
    let mut ids = Vec::new();
    for (path, text) in [("src/a.txt", "alpha"), ("docs/b.txt", "bravo")] {
        ids.push((path, c.upload_blob(&r, text.as_bytes()).unwrap()));
    }
    let v1 = c
        .create_changeset(
            &r,
            NewChangeset {
                parents: vec![],
                changes: ids
                    .iter()
                    .map(|(p, b)| Change::Upsert {
                        path: RepoPath::new(p).unwrap(),
                        blob: *b,
                        mode: FileMode::Regular,
                    })
                    .collect(),
                author: "t".into(),
                message: "v1".into(),
                timestamp_secs: 1,
            },
        )
        .unwrap();
    let edited = c.upload_blob(&r, b"alpha, edited").unwrap();
    let v2 = c
        .create_changeset(&r, new_cs(vec![v1.id], "src/a.txt", edited, "v2"))
        .unwrap();

    let dir = tempfile::tempdir().unwrap();
    let cache = DiskCache::open(dir.path(), 1 << 20).unwrap();
    let before = c.requests_sent();
    let files = Remote::new(&mut c, &cache, r.clone())
        .fetch_changeset(&v1.id, &All)
        .unwrap();
    assert_eq!(files.len(), 2);
    // The root, three trees, two blobs.
    assert_eq!(c.requests_sent() - before, 1 + 3 + 2);

    // Again: the only request is the one that turns a changeset into a tree.
    let before = c.requests_sent();
    Remote::new(&mut c, &cache, r.clone())
        .fetch_changeset(&v1.id, &All)
        .unwrap();
    assert_eq!(c.requests_sent() - before, 1);

    // The edit changed src and the root: two trees and one blob.
    let before = c.requests_sent();
    let files = Remote::new(&mut c, &cache, r.clone())
        .fetch_changeset(&v2.id, &All)
        .unwrap();
    assert_eq!(c.requests_sent() - before, 1 + 2 + 1);
    let a = files
        .iter()
        .find(|(p, _)| p.as_str() == "src/a.txt")
        .unwrap()
        .1
        .blob;
    assert_eq!(cache.get_blob(&a).unwrap().content(), b"alpha, edited");
}

#[test]
fn a_configuration_connects_over_tcp_unix_and_tls() {
    use graftwood_client::config::{ClientConfig, FileConfig};
    let env: std::collections::HashMap<String, String> =
        [("HOME".to_owned(), "/nonexistent".to_owned())].into();

    let plain = TestServer::start(Arc::new(StaticToken::new("tok")));
    let over = |server: String, token: Option<&str>, ca: Option<std::path::PathBuf>| {
        let mut e = env.clone();
        if let Some(t) = token {
            e.insert("GW_TOKEN".into(), t.into());
        }
        let flags = FileConfig {
            server: Some(server),
            ca,
            ..FileConfig::default()
        };
        ClientConfig::resolve(None, &e, flags).unwrap().connect()
    };
    let tcp = format!("127.0.0.1:{}", plain.addr.unwrap().port());
    assert_eq!(
        over(tcp.clone(), None, None).err().unwrap().code(),
        Some(ErrorCode::Unauthorized)
    );
    over(tcp, Some("tok"), None).unwrap().ping().unwrap();
    let unix = format!("unix:{}", plain.socket.as_ref().unwrap().display());
    over(unix, Some("tok"), None).unwrap().ping().unwrap();

    let pki = Pki::new(&["localhost"]);
    let secure = TestServer::start_with(Arc::new(AllowAll), Some(pki.files()));
    let ca = pki.dir.path().join("cert.pem");
    let tls = format!("tls://localhost:{}", secure.addr.unwrap().port());
    over(tls.clone(), None, Some(ca)).unwrap().ping().unwrap();
    // Without a CA to trust, it says what is missing.
    let err = over(tls, None, None).err().unwrap();
    assert!(err.to_string().contains("ca"), "{err}");
    // And with no server configured at all, it says so.
    let none = ClientConfig::resolve(None, &env, FileConfig::default()).unwrap();
    assert!(
        none.connect()
            .err()
            .unwrap()
            .to_string()
            .contains("no server")
    );
}
