//! Transport tests over real sockets.

use std::sync::Arc;
use std::time::Duration;

use graftwood_proto::wire::{
    ClientHello, ErrorCode, Reply, Request, Response, ServerHello, decode_reply,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpStream, UnixStream};
use tokio::sync::oneshot;

use crate::InMemoryServer;
use crate::testutil::repo;
use graftwood_net::frames::{read_frame, write_frame};
use graftwood_net::*;
use std::net::SocketAddr;

const WAIT: Duration = Duration::from_secs(5);

struct Running {
    addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    done: tokio::task::JoinHandle<ServeSummary>,
}

impl Running {
    async fn stop(mut self) -> ServeSummary {
        let _ = self.stop.take().unwrap().send(());
        tokio::time::timeout(WAIT * 3, self.done)
            .await
            .unwrap()
            .unwrap()
    }
}

async fn start(config: NetConfig, auth: Arc<dyn Authenticator>) -> (Running, Arc<InMemoryServer>) {
    let listener = Listener::tcp("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = Arc::new(InMemoryServer::in_memory());
    let (tx, rx) = oneshot::channel::<()>();
    let done = tokio::spawn(serve(
        vec![listener],
        Arc::clone(&server),
        config,
        auth,
        async {
            let _ = rx.await;
        },
    ));
    (
        Running {
            addr,
            stop: Some(tx),
            done,
        },
        server,
    )
}

fn quick() -> NetConfig {
    NetConfig {
        handshake_timeout: Duration::from_millis(400),
        idle_timeout: Duration::from_millis(600),
        stall_timeout: Duration::from_millis(400),
        shutdown_grace: Duration::from_secs(2),
        max_frame: 4096,
        ..NetConfig::default()
    }
}

fn hello(credentials: &[u8]) -> Vec<u8> {
    ClientHello {
        versions: vec![1],
        client: "test".into(),
        credentials: credentials.to_vec(),
    }
    .encode()
}

async fn connect(addr: SocketAddr) -> TcpStream {
    TcpStream::connect(addr).await.unwrap()
}

async fn frame(s: &mut TcpStream) -> Option<Vec<u8>> {
    read_frame(s, 1 << 20, WAIT, WAIT).await.unwrap()
}

async fn handshaken(addr: SocketAddr) -> TcpStream {
    let mut s = connect(addr).await;
    write_frame(&mut s, &hello(b"")).await.unwrap();
    let reply = ServerHello::decode(&frame(&mut s).await.unwrap()).unwrap();
    assert!(
        matches!(reply, ServerHello::Accepted { version: 1, .. }),
        "{reply:?}"
    );
    s
}

async fn call(s: &mut TcpStream, id: u64, request: Request) -> Reply {
    write_frame(s, &request.encode(id)).await.unwrap();
    let (got, reply) = decode_reply(&frame(s).await.unwrap()).unwrap();
    assert_eq!(got, id);
    reply
}

#[tokio::test]
async fn a_client_can_handshake_and_make_requests_in_order() {
    let (running, _) = start(quick(), Arc::new(AllowAll)).await;
    let mut s = handshaken(running.addr).await;
    assert_eq!(call(&mut s, 1, Request::Ping).await, Ok(Response::Pong));
    assert_eq!(
        call(&mut s, 2, Request::ListRefs { repo: repo() }).await,
        Ok(Response::Refs(vec![]))
    );
    // Several requests sent back to back are answered in order.
    for id in 10..15 {
        write_frame(&mut s, &Request::Ping.encode(id))
            .await
            .unwrap();
    }
    for id in 10..15 {
        let (got, reply) = decode_reply(&frame(&mut s).await.unwrap()).unwrap();
        assert_eq!((got, reply), (id, Ok(Response::Pong)));
    }
    drop(s);
    let summary = running.stop().await;
    assert_eq!(
        (summary.accepted, summary.rejected, summary.drained),
        (1, 0, true)
    );
}

#[tokio::test]
async fn a_unix_socket_works_and_is_cleaned_up() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gw.sock");
    let listener = Listener::unix(&path).unwrap();
    let (tx, rx) = oneshot::channel::<()>();
    let server = Arc::new(InMemoryServer::in_memory());
    let task = tokio::spawn(serve(
        vec![listener],
        server,
        quick(),
        Arc::new(AllowAll),
        async {
            let _ = rx.await;
        },
    ));

    use std::os::unix::fs::PermissionsExt;
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o600
    );
    let mut s = UnixStream::connect(&path).await.unwrap();
    write_frame(&mut s, &hello(b"")).await.unwrap();
    let reply = read_frame(&mut s, 1 << 20, WAIT, WAIT)
        .await
        .unwrap()
        .unwrap();
    assert!(matches!(
        ServerHello::decode(&reply).unwrap(),
        ServerHello::Accepted { .. }
    ));
    write_frame(&mut s, &Request::Ping.encode(1)).await.unwrap();
    let reply = read_frame(&mut s, 1 << 20, WAIT, WAIT)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(decode_reply(&reply).unwrap(), (1, Ok(Response::Pong)));
    drop(s);

    tx.send(()).unwrap();
    task.await.unwrap();
    assert!(!path.exists(), "the socket file is removed on shutdown");
}

#[tokio::test]
async fn a_stale_socket_is_replaced_but_other_files_are_not() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("gw.sock");
    drop(Listener::unix(&path).unwrap()); // leaves the socket file behind
    assert!(path.exists());
    Listener::unix(&path).unwrap();

    let file = dir.path().join("precious");
    std::fs::write(&file, "data").unwrap();
    assert_eq!(
        Listener::unix(&file).err().unwrap().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "data");
}

#[tokio::test]
async fn authentication_decides_who_gets_in() {
    let (running, _) = start(quick(), Arc::new(StaticToken::new("letmein"))).await;

    let mut s = connect(running.addr).await;
    write_frame(&mut s, &hello(b"wrong")).await.unwrap();
    let reply = ServerHello::decode(&frame(&mut s).await.unwrap()).unwrap();
    let ServerHello::Rejected(err) = reply else {
        panic!("{reply:?}")
    };
    assert_eq!(err.code, ErrorCode::Unauthorized);
    assert!(!err.message.contains("letmein"));
    assert_eq!(
        frame(&mut s).await,
        None,
        "the connection is closed after a rejection"
    );

    let mut s = connect(running.addr).await;
    write_frame(&mut s, &hello(b"letmein")).await.unwrap();
    let reply = ServerHello::decode(&frame(&mut s).await.unwrap()).unwrap();
    assert!(matches!(reply, ServerHello::Accepted { .. }));
    running.stop().await;
}

#[tokio::test]
async fn bad_hellos_are_refused_with_a_reason() {
    let (running, _) = start(quick(), Arc::new(AllowAll)).await;

    // No common version.
    let mut s = connect(running.addr).await;
    let h = ClientHello {
        versions: vec![7, 9],
        client: "x".into(),
        credentials: vec![],
    };
    write_frame(&mut s, &h.encode()).await.unwrap();
    let ServerHello::Rejected(err) = ServerHello::decode(&frame(&mut s).await.unwrap()).unwrap()
    else {
        panic!()
    };
    assert_eq!(err.code, ErrorCode::UnsupportedVersion);

    // Something else entirely, such as an HTTP request.
    let mut s = connect(running.addr).await;
    s.write_all(b"GET / HTTP/1.1\r\nHost: x\r\n\r\n")
        .await
        .unwrap();
    let mut rest = Vec::new();
    let _ = tokio::time::timeout(WAIT, s.read_to_end(&mut rest))
        .await
        .unwrap();
    // 'GET ' read as a length is over the hello limit, so the server just hangs
    // up. It must not have answered with anything that looks like success.
    assert!(rest.is_empty(), "got {rest:?}");
    running.stop().await;
}

#[tokio::test]
async fn a_silent_connection_is_dropped_after_the_handshake_timeout() {
    let (running, _) = start(quick(), Arc::new(AllowAll)).await;
    let mut s = connect(running.addr).await;
    let mut buf = [0u8; 1];
    let n = tokio::time::timeout(WAIT, s.read(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n, 0);
    running.stop().await;
}

#[tokio::test]
async fn an_idle_connection_is_closed() {
    let (running, _) = start(quick(), Arc::new(AllowAll)).await;
    let mut s = handshaken(running.addr).await;
    assert_eq!(call(&mut s, 1, Request::Ping).await, Ok(Response::Pong));
    assert_eq!(frame(&mut s).await, None, "closed after the idle timeout");
    running.stop().await;
}

#[tokio::test]
async fn a_peer_that_stalls_mid_frame_is_dropped() {
    let (running, _) = start(quick(), Arc::new(AllowAll)).await;
    let mut s = handshaken(running.addr).await;
    // Promise 100 bytes, send 3, then say nothing.
    s.write_all(&[0, 0, 0, 100, 1, 2, 3]).await.unwrap();
    let mut buf = [0u8; 16];
    let n = tokio::time::timeout(WAIT, s.read(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(n, 0);
    running.stop().await;
}

#[tokio::test]
async fn an_oversized_frame_is_refused_without_reading_it() {
    let (running, _) = start(quick(), Arc::new(AllowAll)).await;
    let mut s = handshaken(running.addr).await;
    // Claim 4 GiB. Nothing is sent after the prefix.
    s.write_all(&u32::MAX.to_be_bytes()).await.unwrap();
    let (id, reply) = decode_reply(&frame(&mut s).await.unwrap()).unwrap();
    assert_eq!(id, 0);
    assert_eq!(reply.unwrap_err().code, ErrorCode::TooLarge);
    assert_eq!(frame(&mut s).await, None);
    running.stop().await;
}

#[tokio::test]
async fn an_unreadable_request_gets_an_error_and_the_connection_survives() {
    let (running, _) = start(quick(), Arc::new(AllowAll)).await;
    let mut s = handshaken(running.addr).await;
    write_frame(&mut s, &[1, 250]).await.unwrap();
    let (id, reply) = decode_reply(&frame(&mut s).await.unwrap()).unwrap();
    assert_eq!(id, 0);
    assert_eq!(reply.unwrap_err().code, ErrorCode::BadRequest);
    assert_eq!(call(&mut s, 5, Request::Ping).await, Ok(Response::Pong));
    running.stop().await;
}

#[tokio::test]
async fn connections_over_the_limit_are_told_so() {
    let config = NetConfig {
        max_connections: 2,
        ..quick()
    };
    let (running, _) = start(config, Arc::new(AllowAll)).await;
    let _a = handshaken(running.addr).await;
    let _b = handshaken(running.addr).await;

    let mut c = connect(running.addr).await;
    let ServerHello::Rejected(err) = ServerHello::decode(&frame(&mut c).await.unwrap()).unwrap()
    else {
        panic!("expected a rejection")
    };
    assert_eq!(err.code, ErrorCode::Unavailable);

    // When one leaves, a new one fits.
    drop(_a);
    tokio::time::sleep(Duration::from_millis(100)).await;
    let _d = handshaken(running.addr).await;
    let summary = running.stop().await;
    assert_eq!(summary.rejected, 1);
}

#[tokio::test]
async fn shutdown_closes_idle_connections_and_finishes_running_requests() {
    let config = NetConfig {
        idle_timeout: Duration::from_secs(60),
        ..quick()
    };
    let (running, server) = start(config, Arc::new(AllowAll)).await;
    let mut s = handshaken(running.addr).await;

    // A long poll that will be in flight when shutdown begins.
    let r = repo();
    write_frame(
        &mut s,
        &Request::RefUpdates {
            repo: r,
            after_seq: 0,
            limit: 10,
            wait_millis: 500,
        }
        .encode(9),
    )
    .await
    .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    let _ = &server;
    let stopping = tokio::spawn(running.stop());

    // The running request is still answered.
    let (id, reply) = decode_reply(&frame(&mut s).await.unwrap()).unwrap();
    assert_eq!((id, reply), (9, Ok(Response::RefUpdates(vec![]))));
    // Then the connection is closed.
    assert_eq!(frame(&mut s).await, None);
    let summary = stopping.await.unwrap();
    assert!(summary.drained);
}

#[tokio::test]
async fn many_clients_at_once_all_get_answers() {
    let (running, _) = start(
        NetConfig {
            max_frame: 1 << 20,
            ..quick()
        },
        Arc::new(AllowAll),
    )
    .await;
    let addr = running.addr;
    let mut tasks = Vec::new();
    for n in 0..40u64 {
        tasks.push(tokio::spawn(async move {
            let mut s = handshaken(addr).await;
            for i in 0..10 {
                assert_eq!(
                    call(&mut s, n * 100 + i, Request::Ping).await,
                    Ok(Response::Pong)
                );
            }
        }));
    }
    for t in tasks {
        t.await.unwrap();
    }
    running.stop().await;
}

#[tokio::test]
async fn operations_from_version_two_are_refused_on_a_version_one_connection() {
    let (running, _) = start(quick(), Arc::new(AllowAll)).await;
    let blame = Request::CopiesIn {
        repo: repo(),
        changeset: graftwood_core::ChangesetId::from_bytes([1; 32]),
    };

    // A client that only speaks version 1.
    let mut old = connect(running.addr).await;
    let hello = ClientHello {
        versions: vec![1],
        client: "old".into(),
        credentials: vec![],
    };
    write_frame(&mut old, &hello.encode()).await.unwrap();
    let ServerHello::Accepted { version, .. } =
        ServerHello::decode(&frame(&mut old).await.unwrap()).unwrap()
    else {
        panic!("accepted")
    };
    assert_eq!(version, 1);
    let err = call(&mut old, 1, blame.clone()).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::BadRequest);
    assert!(err.message.contains("version 2"), "{}", err.message);
    // The connection is still usable, and version 1 operations still work.
    assert_eq!(call(&mut old, 2, Request::Ping).await, Ok(Response::Pong));

    // A current client gets version 2 and the operation is carried out (the
    // changeset does not exist, which is a different error).
    let mut new = connect(running.addr).await;
    let hello = ClientHello {
        versions: vec![1, 2],
        client: "new".into(),
        credentials: vec![],
    };
    write_frame(&mut new, &hello.encode()).await.unwrap();
    let ServerHello::Accepted { version, .. } =
        ServerHello::decode(&frame(&mut new).await.unwrap()).unwrap()
    else {
        panic!("accepted")
    };
    assert_eq!(version, 2);
    let err = call(&mut new, 1, blame).await.unwrap_err();
    assert_eq!(err.code, ErrorCode::MissingChangeset);
    running.stop().await;
}
