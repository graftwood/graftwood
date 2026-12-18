//! Helpers shared by the tier tests.
#![allow(dead_code)]

use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use graftwood_client::config::ServerAddr;
use graftwood_client::pool::RetryPolicy;
use graftwood_client::{Client, ClientError, Options};
use graftwood_net::{AllowAll, Authenticator, Handler, Identity, Listener, NetConfig, serve};
use graftwood_proto::wire::{Reply, Request};
use graftwood_tier::{ClientUpstream, Role, UpstreamConfig};
use tokio::sync::oneshot;

/// A tier running on its own thread.
pub struct Node {
    pub addr: SocketAddr,
    stop: Option<oneshot::Sender<()>>,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Node {
    pub fn start<H: Handler>(role: Role, handler: Arc<H>) -> Self {
        let (tx, rx) = oneshot::channel::<()>();
        let (ready, ready_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(async move {
                    let listener = Listener::tcp("127.0.0.1:0").await.unwrap();
                    ready.send(listener.local_addr().unwrap()).unwrap();
                    let config = NetConfig {
                        server_name: role.announcement(),
                        ..NetConfig::default()
                    };
                    serve(vec![listener], handler, config, Arc::new(AllowAll), async {
                        let _ = rx.await;
                    })
                    .await;
                });
        });
        Self {
            addr: ready_rx.recv().unwrap(),
            stop: Some(tx),
            thread: Some(thread),
        }
    }

    /// Start with the given way of checking who connects.
    pub fn start_auth<H: Handler>(
        role: Role,
        handler: Arc<H>,
        auth: Arc<dyn Authenticator>,
    ) -> Self {
        let (tx, rx) = oneshot::channel::<()>();
        let (ready, ready_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(async move {
                    let listener = Listener::tcp("127.0.0.1:0").await.unwrap();
                    ready.send(listener.local_addr().unwrap()).unwrap();
                    let config = NetConfig {
                        server_name: role.announcement(),
                        ..NetConfig::default()
                    };
                    serve(vec![listener], handler, config, auth, async {
                        let _ = rx.await;
                    })
                    .await;
                });
        });
        Self {
            addr: ready_rx.recv().unwrap(),
            stop: Some(tx),
            thread: Some(thread),
        }
    }

    /// Start on a given address (which must be free).
    pub fn start_on<H: Handler>(addr: SocketAddr, role: Role, handler: Arc<H>) -> Self {
        let (tx, rx) = oneshot::channel::<()>();
        let (ready, ready_rx) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            tokio::runtime::Runtime::new()
                .unwrap()
                .block_on(async move {
                    let listener = Listener::tcp(addr).await.unwrap();
                    ready.send(listener.local_addr().unwrap()).unwrap();
                    let config = NetConfig {
                        server_name: role.announcement(),
                        ..NetConfig::default()
                    };
                    serve(vec![listener], handler, config, Arc::new(AllowAll), async {
                        let _ = rx.await;
                    })
                    .await;
                });
        });
        Self {
            addr: ready_rx.recv().unwrap(),
            stop: Some(tx),
            thread: Some(thread),
        }
    }

    pub fn stop(&mut self) {
        let _ = self.stop.take().map(|s| s.send(()));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }

    /// Stop and wait, consuming the node.
    pub fn stop_now(mut self) {
        self.stop();
    }

    pub fn client(&self) -> Client {
        Client::connect_tcp(self.addr, &Options::default()).unwrap()
    }
}

impl Drop for Node {
    fn drop(&mut self) {
        self.stop();
    }
}

pub fn upstream(role: Role, addr: SocketAddr) -> Result<Arc<ClientUpstream>, ClientError> {
    upstream_with(role, addr, None)
}

pub fn upstream_with(
    role: Role,
    addr: SocketAddr,
    token: Option<String>,
) -> Result<Arc<ClientUpstream>, ClientError> {
    ClientUpstream::connect(UpstreamConfig {
        role,
        addr: ServerAddr::Tcp(addr.to_string()),
        ca_pem: None,
        token,
        max_connections: 4,
        retry: RetryPolicy {
            attempts: 2,
            first_pause: Duration::from_millis(1),
            longest_pause: Duration::from_millis(2),
        },
        timeout: Duration::from_secs(5),
    })
}

/// Counts what reaches a handler, by operation number, and can be made to
/// refuse, as a server under load or an outage would.
pub struct Counting<H> {
    pub inner: H,
    pub by_op: [AtomicU64; 32],
    pub total: AtomicU64,
    /// How long each object read takes, to make the server slow.
    pub delay: std::sync::Mutex<Duration>,
    pub current: std::sync::atomic::AtomicUsize,
    /// The most requests that were ever being handled at once.
    pub peak: std::sync::atomic::AtomicUsize,
}

impl<H> Counting<H> {
    pub fn new(inner: H) -> Self {
        Self {
            inner,
            by_op: std::array::from_fn(|_| AtomicU64::new(0)),
            total: AtomicU64::new(0),
            delay: std::sync::Mutex::new(Duration::ZERO),
            current: std::sync::atomic::AtomicUsize::new(0),
            peak: std::sync::atomic::AtomicUsize::new(0),
        }
    }

    pub fn count(&self, op: u8) -> u64 {
        self.by_op[usize::from(op)].load(Ordering::SeqCst)
    }

    pub fn set_delay(&self, delay: Duration) {
        *self.delay.lock().unwrap() = delay;
    }

    pub fn peak(&self) -> usize {
        self.peak.load(Ordering::SeqCst)
    }

    pub fn total(&self) -> u64 {
        self.total.load(Ordering::SeqCst)
    }

    /// Requests for objects (operations 1 to 4).
    pub fn object_requests(&self) -> u64 {
        (1..=4).map(|op| self.count(op)).sum()
    }
}

impl<H: Handler> Handler for Counting<H> {
    fn handle(&self, request: Request) -> Reply {
        self.handle_as(&Identity::anonymous(), request)
    }

    fn handle_as(&self, who: &Identity, request: Request) -> Reply {
        self.by_op[usize::from(request.opcode())].fetch_add(1, Ordering::SeqCst);
        self.total.fetch_add(1, Ordering::SeqCst);
        let now = self.current.fetch_add(1, Ordering::SeqCst) + 1;
        self.peak.fetch_max(now, Ordering::SeqCst);
        let delay = *self.delay.lock().unwrap();
        if request.opcode() >= 1 && request.opcode() <= 4 {
            std::thread::sleep(delay);
        }
        let reply = self.inner.handle_as(who, request);
        self.current.fetch_sub(1, Ordering::SeqCst);
        reply
    }
}
