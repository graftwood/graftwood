//! `CommitSize` for Graftwood: the request bytes `gw` sends to commit each change.
//!
//! The bytes are counted at the client's side of the connection, by a small forwarder
//! between `gw` and the server, so the scenario needs no hook in the server.

use std::io::Read;
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use super::{RunningServer, gw, path_arg};
use crate::size::{COMMITS, edits};
use crate::{Error, Fixture, Result};

/// A forwarder that counts the bytes clients send through it.
struct CountingProxy {
    address: SocketAddr,
    sent: Arc<AtomicU64>,
}

impl CountingProxy {
    /// Forwards connections to `upstream`. The threads end with the process.
    fn start(upstream: SocketAddr) -> Result<Self> {
        let io = |source| Error::Io {
            path: "counting proxy".into(),
            source,
        };
        let listener = TcpListener::bind("127.0.0.1:0").map_err(io)?;
        let address = listener.local_addr().map_err(io)?;
        let sent = Arc::new(AtomicU64::new(0));
        let counter = Arc::clone(&sent);
        std::thread::spawn(move || {
            for client in listener.incoming().flatten() {
                let Ok(server) = TcpStream::connect(upstream) else {
                    continue;
                };
                let (Ok(client_read), Ok(server_write)) = (client.try_clone(), server.try_clone())
                else {
                    continue;
                };
                let counter = Arc::clone(&counter);
                std::thread::spawn(move || copy(client_read, server_write, Some(&counter)));
                std::thread::spawn(move || copy(server, client, None));
            }
        });
        Ok(Self { address, sent })
    }

    fn base(&self) -> String {
        format!("http://{}", self.address)
    }

    fn bytes(&self) -> u64 {
        self.sent.load(Ordering::SeqCst)
    }
}

/// Copies `from` to `to` until either ends, adding each chunk to `counter`.
fn copy(mut from: TcpStream, mut to: TcpStream, counter: Option<&AtomicU64>) {
    use std::io::Write;
    let mut buffer = [0_u8; 16 * 1024];
    while let Ok(read) = from.read(&mut buffer) {
        if read == 0 || to.write_all(&buffer[..read]).is_err() {
            break;
        }
        if let Some(counter) = counter {
            counter.fetch_add(read as u64, Ordering::SeqCst);
        }
    }
    let _ = to.shutdown(std::net::Shutdown::Write);
}

/// The request bytes `gw commit` sent for each of the scenario's commits, in order, on a
/// repository imported from `fixture`.
///
/// # Errors
///
/// Returns [`Error::Io`] when the work directory or a file cannot be written, and
/// [`Error::Server`] or the client's error when `gw` fails.
pub fn commit_sizes(fixture: &Fixture, workdir: &Path) -> Result<Vec<u64>> {
    crate::git::reset(workdir)?;
    let repo = workdir.join("repo");
    fixture.write_to(&repo)?;
    let repo_arg = path_arg(&repo)?;
    let server = RunningServer::start(None)?;
    let direct = server.base();
    let upstream: SocketAddr = direct
        .trim_start_matches("http://")
        .parse()
        .map_err(|_| Error::Server(format!("cannot read the server address {direct}")))?;
    let proxy = CountingProxy::start(upstream)?;
    let base = proxy.base();
    // Imported through the forwarder, so the working copy's remote is the forwarder and a
    // commit asks nothing extra of it: only what the commit sends is counted.
    gw(&["--server", &base, "--no-daemon", "import", &repo_arg])?;
    let mut sizes = Vec::with_capacity(COMMITS);
    for index in 0..COMMITS {
        for (path, contents) in edits(fixture, index) {
            let file = repo.join(path);
            std::fs::write(&file, contents).map_err(|source| Error::Io { path: file, source })?;
        }
        let before = proxy.bytes();
        gw(&[
            "--server",
            &base,
            "--no-daemon",
            "commit",
            "-m",
            &format!("commit {index}"),
            "--dir",
            &repo_arg,
        ])?;
        sizes.push(proxy.bytes() - before);
    }
    Ok(sizes)
}
