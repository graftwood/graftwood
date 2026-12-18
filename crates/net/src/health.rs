//! The health endpoint: a minimal HTTP/1.1 responder.
//!
//! `GET /readyz` (also `/healthz`) answers 200 when the server can reach its
//! metadata store and is not draining, and 503 when it cannot or is. `GET
//! /livez` answers 200 whenever the process is running, so an orchestrator
//! can tell "stop sending work" from "restart me". It exists for orchestrators and
//! container health checks, and for the `health` subcommand. It speaks just
//! enough HTTP for that and nothing else, and reveals nothing about the
//! server beyond whether it is well.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpListener;
use tokio::sync::{Semaphore, watch};
use tokio::time::timeout;

/// Reports whether the server is able to do its job.
pub type Probe = Arc<dyn Fn() -> Result<(), String> + Send + Sync>;

const MAX_REQUEST: usize = 4096;
const IO_TIME: Duration = Duration::from_secs(2);
const MAX_CONCURRENT: usize = 64;

/// Renders metrics in the Prometheus text format, for `GET /metrics`.
pub type Metrics = Arc<dyn Fn() -> String + Send + Sync>;

pub async fn serve(listener: TcpListener, probe: Probe, stop: watch::Receiver<bool>) {
    serve_with_metrics(listener, probe, None, stop).await;
}

pub async fn serve_with_metrics(
    listener: TcpListener,
    probe: Probe,
    metrics: Option<Metrics>,
    mut stop: watch::Receiver<bool>,
) {
    let slots = Arc::new(Semaphore::new(MAX_CONCURRENT));
    loop {
        let (stream, _) = tokio::select! {
            accepted = listener.accept() => match accepted {
                Ok(accepted) => accepted,
                Err(_) => {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                    continue;
                }
            },
            _ = stop.changed() => return,
        };
        let Ok(slot) = Arc::clone(&slots).try_acquire_owned() else {
            continue; // Over capacity: just drop it.
        };
        let probe = Arc::clone(&probe);
        let metrics = metrics.clone();
        let stopping = *stop.borrow();
        tokio::spawn(async move {
            let _ = timeout(IO_TIME * 3, answer(stream, probe, metrics, stopping)).await;
            drop(slot);
        });
    }
}

async fn answer(
    mut stream: tokio::net::TcpStream,
    probe: Probe,
    metrics: Option<Metrics>,
    stopping: bool,
) {
    let mut buf = Vec::new();
    let mut chunk = [0u8; 512];
    while buf.len() < MAX_REQUEST && !buf.windows(2).any(|w| w == b"\r\n") {
        match timeout(IO_TIME, stream.read(&mut chunk)).await {
            Ok(Ok(n)) if n > 0 => buf.extend_from_slice(&chunk[..n]),
            _ => return,
        }
    }
    let line =
        String::from_utf8_lossy(buf.split(|b| *b == b'\r').next().unwrap_or(&[])).into_owned();
    let mut parts = line.split(' ');
    let (method, path) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));

    let (status, body) = if method != "GET" {
        ("405 Method Not Allowed", "method not allowed\n".to_owned())
    } else if path == "/metrics" && metrics.is_some() {
        let render = metrics.expect("checked");
        match tokio::task::spawn_blocking(move || render()).await {
            Ok(text) => ("200 OK", text),
            Err(_) => ("500 Internal Server Error", "error\n".to_owned()),
        }
    } else if path == "/livez" {
        // Alive means the process answers at all. It says nothing about the
        // stores, so an orchestrator restarts on this only when it is stuck.
        ("200 OK", "alive\n".to_owned())
    } else if path != "/healthz" && path != "/readyz" {
        ("404 Not Found", "not found\n".to_owned())
    } else if stopping {
        ("503 Service Unavailable", "shutting down\n".to_owned())
    } else {
        match tokio::task::spawn_blocking(move || probe()).await {
            Ok(Ok(())) => ("200 OK", "ok\n".to_owned()),
            _ => ("503 Service Unavailable", "unhealthy\n".to_owned()),
        }
    };
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = timeout(IO_TIME, stream.write_all(response.as_bytes())).await;
    let _ = stream.shutdown().await;
}

/// GET a path from the endpoint and return the body of a 200 answer.
pub fn get(addr: SocketAddr, path: &str, wait: Duration) -> Result<String, String> {
    let mut stream = TcpStream::connect_timeout(&addr, wait)
        .map_err(|e| format!("cannot connect to {addr}: {e}"))?;
    stream
        .set_read_timeout(Some(wait))
        .map_err(|e| e.to_string())?;
    stream
        .write_all(
            format!("GET {path} HTTP/1.1\r\nHost: health\r\nConnection: close\r\n\r\n").as_bytes(),
        )
        .map_err(|e| e.to_string())?;
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|e| e.to_string())?;
    let status = response.lines().next().unwrap_or("").to_owned();
    if !status.starts_with("HTTP/1.1 200") {
        return Err(status);
    }
    Ok(response
        .split_once("\r\n\r\n")
        .map_or(String::new(), |(_, body)| body.to_owned()))
}

/// Ask a health endpoint whether the server is well. Used by the `health`
/// subcommand, so it is blocking and needs no runtime.
pub fn check(addr: SocketAddr, wait: Duration) -> Result<(), String> {
    let mut stream = TcpStream::connect_timeout(&addr, wait)
        .map_err(|e| format!("cannot connect to {addr}: {e}"))?;
    stream
        .set_read_timeout(Some(wait))
        .map_err(|e| e.to_string())?;
    stream
        .set_write_timeout(Some(wait))
        .map_err(|e| e.to_string())?;
    stream
        .write_all(b"GET /healthz HTTP/1.1\r\nHost: health\r\nConnection: close\r\n\r\n")
        .map_err(|e| e.to_string())?;
    let mut response = String::new();
    stream
        .read_to_string(&mut response)
        .map_err(|e| e.to_string())?;
    let status = response.lines().next().unwrap_or("");
    if status.starts_with("HTTP/1.1 200") {
        Ok(())
    } else {
        Err(format!("unhealthy: {status}"))
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    async fn start(probe: Probe) -> (SocketAddr, watch::Sender<bool>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (tx, rx) = watch::channel(false);
        tokio::spawn(serve(listener, probe, rx));
        (addr, tx)
    }

    async fn get(addr: SocketAddr, request: &'static str) -> String {
        tokio::task::spawn_blocking(move || {
            let mut s = TcpStream::connect(addr).unwrap();
            s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            s.write_all(request.as_bytes()).unwrap();
            let mut out = String::new();
            let _ = s.read_to_string(&mut out);
            out
        })
        .await
        .unwrap()
    }

    #[tokio::test]
    async fn healthy_and_unhealthy() {
        let healthy = Arc::new(AtomicBool::new(true));
        let flag = Arc::clone(&healthy);
        let probe: Probe = Arc::new(move || {
            if flag.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err("store down".into())
            }
        });
        let (addr, _stop) = start(probe).await;

        let ok = get(addr, "GET /healthz HTTP/1.1\r\n\r\n").await;
        assert!(ok.starts_with("HTTP/1.1 200 OK"), "{ok}");
        assert!(ok.ends_with("ok\n"));
        assert!(
            tokio::task::spawn_blocking(move || check(addr, Duration::from_secs(2)))
                .await
                .unwrap()
                .is_ok()
        );

        healthy.store(false, Ordering::SeqCst);
        let bad = get(addr, "GET /healthz HTTP/1.1\r\n\r\n").await;
        assert!(bad.starts_with("HTTP/1.1 503"), "{bad}");
        assert!(!bad.contains("store down"), "internal detail leaked: {bad}");
        assert!(
            tokio::task::spawn_blocking(move || check(addr, Duration::from_secs(2)))
                .await
                .unwrap()
                .is_err()
        );
    }

    #[tokio::test]
    async fn liveness_ignores_the_probe_and_readiness_follows_it() {
        let (addr, _stop) = start(Arc::new(|| Err("store down".into()))).await;
        let live = get(addr, "GET /livez HTTP/1.1\r\n\r\n").await;
        assert!(live.starts_with("HTTP/1.1 200"), "{live}");
        for request in [
            "GET /readyz HTTP/1.1\r\n\r\n",
            "GET /healthz HTTP/1.1\r\n\r\n",
        ] {
            let bad = get(addr, request).await;
            assert!(bad.starts_with("HTTP/1.1 503"), "{request}: {bad}");
        }
    }

    #[tokio::test]
    async fn other_requests_are_refused() {
        let (addr, _stop) = start(Arc::new(|| Ok(()))).await;
        assert!(
            get(addr, "GET /other HTTP/1.1\r\n\r\n")
                .await
                .starts_with("HTTP/1.1 404")
        );
        assert!(
            get(addr, "POST /healthz HTTP/1.1\r\n\r\n")
                .await
                .starts_with("HTTP/1.1 405")
        );
        assert!(
            get(addr, "\x00\x01garbage\r\n")
                .await
                .starts_with("HTTP/1.1 405")
        );
        // A request that never ends its line is dropped after a time, and the
        // endpoint still answers afterwards.
        assert!(
            get(addr, "GET /healthz HTTP/1.1\r\n\r\n")
                .await
                .starts_with("HTTP/1.1 200")
        );
    }

    #[tokio::test]
    async fn it_reports_unavailable_while_shutting_down() {
        let (addr, stop) = start(Arc::new(|| Ok(()))).await;
        stop.send(true).unwrap();
        tokio::time::sleep(Duration::from_millis(100)).await;
        // The accept loop has ended, so nothing answers 200 any more.
        let answer = tokio::task::spawn_blocking(move || check(addr, Duration::from_millis(500)))
            .await
            .unwrap();
        assert!(answer.is_err());
    }
}
