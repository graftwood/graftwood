//! Tests for load shedding, over a router with one slow route behind the gate
//! and one health route outside it, as the real router is arranged.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::sync::Arc;
use std::time::Duration;

use axum::Router;
use axum::middleware::from_fn_with_state;
use axum::routing::get;

use super::{Gate, shed};
use crate::serve::{self, Bounds};

/// Serves `/slow` (300 ms, behind the gate) and `/healthz` (outside it).
fn start(max_in_flight: usize, max_queued: usize) -> String {
    let gate: Arc<Gate> = Gate::new(max_in_flight, max_queued);
    let slow = Router::new()
        .route(
            "/slow",
            get(|| async {
                tokio::time::sleep(Duration::from_millis(300)).await;
                "done"
            }),
        )
        .layer(from_fn_with_state(gate, shed));
    let app = slow.route("/healthz", get(|| async { "ok" }));
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Runtime::new()
            .unwrap()
            .block_on(async move {
                let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
                sender.send(listener.local_addr().unwrap()).unwrap();
                let bounds = Bounds {
                    max_connections: 64,
                    header_timeout: Duration::from_secs(10),
                };
                serve::run(
                    vec![serve::Bound::Tcp(listener)],
                    app,
                    bounds,
                    std::future::pending(),
                )
                .await
                .unwrap();
            });
    });
    format!("http://{}", receiver.recv().unwrap())
}

fn get_status(url: &str) -> (u16, String) {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let mut response = agent.get(url).call().unwrap();
    (
        response.status().as_u16(),
        response.body_mut().read_to_string().unwrap(),
    )
}

#[test]
fn a_request_past_the_bound_is_shed_with_processed_false_and_health_still_answers() {
    let base = start(1, 0);
    let first = {
        let url = format!("{base}/slow");
        std::thread::spawn(move || get_status(&url))
    };
    std::thread::sleep(Duration::from_millis(100));
    let (status, body) = get_status(&format!("{base}/slow"));
    assert_eq!(status, 503);
    let body: serde_json::Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["code"], "Unavailable");
    assert_eq!(body["processed"], false);
    assert_eq!(
        get_status(&format!("{base}/healthz")),
        (200, "ok".to_owned())
    );
    assert_eq!(first.join().unwrap(), (200, "done".to_owned()));
}

#[test]
fn a_request_in_the_queue_waits_for_a_slot_and_is_served() {
    let base = start(1, 1);
    let url = format!("{base}/slow");
    let a = {
        let url = url.clone();
        std::thread::spawn(move || get_status(&url))
    };
    std::thread::sleep(Duration::from_millis(100));
    let b = {
        let url = url.clone();
        std::thread::spawn(move || get_status(&url))
    };
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(get_status(&url).0, 503, "the third finds the queue full");
    assert_eq!(a.join().unwrap().0, 200);
    assert_eq!(b.join().unwrap().0, 200, "the queued one is served after");
    assert_eq!(get_status(&url).0, 200, "a freed slot serves again");
}
