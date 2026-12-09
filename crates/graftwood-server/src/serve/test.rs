//! Tests for the accept loop: connections bounded, headers on a deadline.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::{Duration, Instant};

use axum::Router;
use axum::routing::get;

use super::{Bounds, run};

fn start(bounds: Bounds) -> std::net::SocketAddr {
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                sender.send(listener.local_addr().unwrap()).unwrap();
                let app = Router::new().route("/healthz", get(|| async { "ok" }));
                run(
                    vec![super::Bound::Tcp(listener)],
                    app,
                    bounds,
                    std::future::pending(),
                )
                .await
                .unwrap();
            });
    });
    receiver.recv().unwrap()
}

fn request(addr: std::net::SocketAddr) -> String {
    let mut stream = TcpStream::connect(addr).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    stream
        .write_all(b"GET /healthz HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n")
        .unwrap();
    let mut out = String::new();
    stream.read_to_string(&mut out).unwrap();
    out
}

#[test]
fn a_connection_that_never_sends_headers_is_closed_and_the_server_still_answers() {
    let addr = start(Bounds {
        max_connections: 8,
        header_timeout: Duration::from_millis(300),
    });
    let mut idle = TcpStream::connect(addr).unwrap();
    idle.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    let started = Instant::now();
    let mut buf = [0u8; 16];
    // The server closes it (an empty read, or a `408` and then a close) by the deadline.
    let mut closed = false;
    while started.elapsed() < Duration::from_secs(4) {
        match idle.read(&mut buf) {
            Ok(0) | Err(_) => {
                closed = true;
                break;
            }
            Ok(_) => {}
        }
    }
    assert!(closed, "the slow connection was not closed");
    assert!(
        started.elapsed() < Duration::from_secs(3),
        "closed by the header deadline"
    );
    assert!(
        request(addr).starts_with("HTTP/1.1 200"),
        "a normal request is still served"
    );
}

#[test]
fn only_as_many_connections_are_served_as_the_bound_allows() {
    let addr = start(Bounds {
        max_connections: 1,
        header_timeout: Duration::from_secs(30),
    });
    // The first connection holds the only permit, sending nothing.
    let holder = TcpStream::connect(addr).unwrap();
    let waiter = std::thread::spawn(move || request(addr));
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        !waiter.is_finished(),
        "the second connection waits for a permit"
    );
    drop(holder);
    assert!(waiter.join().unwrap().starts_with("HTTP/1.1 200"));
}

#[tokio::test]
async fn a_connection_the_trust_check_refuses_is_closed_without_an_answer() {
    use std::sync::Arc;

    use axum::Router;
    use hyper_util::server::graceful::GracefulShutdown;
    use tokio::net::TcpListener;
    use tokio::sync::{Semaphore, watch};

    let listener = Arc::new(TcpListener::bind("127.0.0.1:0").await.unwrap());
    let addr = listener.local_addr().unwrap();
    let (_stop, stopped) = watch::channel(false);
    let bounds = Bounds {
        max_connections: 4,
        header_timeout: Duration::from_secs(5),
    };
    tokio::spawn(super::accept_loop(
        move || {
            let listener = Arc::clone(&listener);
            async move { listener.accept().await.map(|(stream, _)| stream) }
        },
        |_: &tokio::net::TcpStream| false,
        Router::new().route("/healthz", get(|| async { "ok" })),
        bounds,
        Arc::new(Semaphore::new(4)),
        Arc::new(GracefulShutdown::new()),
        stopped,
    ));
    let answered = tokio::task::spawn_blocking(move || {
        let mut stream = TcpStream::connect(addr).unwrap();
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        let _ = stream.write_all(b"GET /healthz HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\r\n");
        let mut out = String::new();
        let _ = stream.read_to_string(&mut out);
        out
    })
    .await
    .unwrap();
    assert_eq!(answered, "", "a refused peer gets no answer");
}
