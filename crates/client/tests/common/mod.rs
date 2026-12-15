//! Helpers shared by the client's integration tests.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use graftwood_client::{Client, ClientError, Options};
use graftwood_server::InMemoryServer;
use graftwood_server::net::{Authenticator, Listener, NetConfig, serve};
use tokio::sync::oneshot;

/// A server running on its own thread and runtime.
pub struct TestServer {
    pub addr: Option<SocketAddr>,
    pub socket: Option<std::path::PathBuf>,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
    _dir: tempfile::TempDir,
}

impl TestServer {
    pub fn start(auth: Arc<dyn Authenticator>) -> Self {
        Self::start_with(auth, None)
    }

    pub fn start_with(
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

    pub fn tcp(&self, options: &Options) -> Result<Client, ClientError> {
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

pub struct Pki {
    pub dir: tempfile::TempDir,
    pub cert_pem: String,
}

impl Pki {
    pub fn new(names: &[&str]) -> Self {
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

    pub fn files(&self) -> (std::path::PathBuf, std::path::PathBuf) {
        (
            self.dir.path().join("cert.pem"),
            self.dir.path().join("key.pem"),
        )
    }
}

pub fn tls_options() -> Options {
    Options {
        timeout: Some(Duration::from_secs(3)),
        ..Options::default()
    }
}
