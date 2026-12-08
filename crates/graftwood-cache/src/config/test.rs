//! Tests for the cache's command line.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use clap::Parser;
use graftwood_listen::Listen;

use super::{CacheConfig, DEFAULT_LISTEN};

#[test]
fn the_defaults_listen_on_loopback_and_fetch_from_the_local_server() {
    let config = CacheConfig::try_parse_from(["graftwood-cache"]).unwrap();
    assert_eq!(
        config.listen,
        vec![Listen::Tcp(DEFAULT_LISTEN.parse().unwrap())]
    );
    assert_eq!(config.upstream, graftwood::DEFAULT_SERVER);
    assert_eq!(
        (config.upstream_concurrency, config.upstream_queue),
        (16, 64)
    );
    assert!(!config.allow_remote_clients && !config.allow_insecure_http);
}

#[test]
fn every_option_is_read_from_the_command_line() {
    let config = CacheConfig::try_parse_from([
        "graftwood-cache",
        "--listen",
        "unix:/run/c.sock",
        "--upstream",
        "https://graftwood.example",
        "--max-bytes",
        "1000",
        "--upstream-concurrency",
        "2",
        "--upstream-queue",
        "3",
        "--ca-file",
        "/etc/ca.pem",
        "--allow-remote-clients",
        "--allow-insecure-http",
    ])
    .unwrap();
    assert_eq!(config.listen, vec![Listen::Unix("/run/c.sock".into())]);
    assert_eq!(config.upstream, "https://graftwood.example");
    assert_eq!(config.max_bytes, 1000);
    assert_eq!((config.upstream_concurrency, config.upstream_queue), (2, 3));
    assert_eq!(
        config.ca_file.as_deref(),
        Some(std::path::Path::new("/etc/ca.pem"))
    );
    assert!(config.allow_remote_clients && config.allow_insecure_http);
    let built = CacheConfig::new(Listen::Tcp("127.0.0.1:0".parse().unwrap()), "http://u");
    assert_eq!(built.upstream, "http://u");
}
