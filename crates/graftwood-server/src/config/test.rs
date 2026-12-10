//! Unit tests for server configuration parsing.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use clap::Parser;

use super::{DEFAULT_LISTEN, Listen, ServerConfig};

#[test]
fn the_default_listens_on_loopback() {
    assert_eq!(
        ServerConfig::default().listen,
        vec![Listen::Tcp(DEFAULT_LISTEN.parse().unwrap())]
    );
}

#[test]
fn listen_is_read_from_the_command_line() {
    let config =
        ServerConfig::try_parse_from(["graftwood-server", "--listen", "0.0.0.0:9000"]).unwrap();
    assert_eq!(
        config.listen,
        vec![Listen::Tcp("0.0.0.0:9000".parse().unwrap())]
    );
}

#[test]
fn an_invalid_listen_address_is_rejected() {
    let parsed = ServerConfig::try_parse_from(["graftwood-server", "--listen", "not-an-address"]);
    assert!(parsed.is_err());
}

#[test]
fn the_data_directory_is_optional_and_read_from_the_command_line() {
    let without = ServerConfig::try_parse_from(["graftwood-server"]).unwrap();
    assert_eq!(without.data_dir, None);
    let with = ServerConfig::try_parse_from(["graftwood-server", "--data-dir", "/srv/gw"]).unwrap();
    assert_eq!(
        with.data_dir.as_deref(),
        Some(std::path::Path::new("/srv/gw"))
    );
}

#[test]
fn with_data_dir_sets_the_directory_and_keeps_the_rest() {
    let config = ServerConfig::default().with_data_dir("/srv/gw");
    assert_eq!(
        config.data_dir.as_deref(),
        Some(std::path::Path::new("/srv/gw"))
    );
    assert_eq!(config.listen, ServerConfig::default().listen);
}

#[test]
fn request_bounds_replace_the_defaults() {
    let config = ServerConfig::default().with_request_bounds(3, 5);
    assert_eq!((config.max_in_flight, config.max_queued), (3, 5));
}

#[test]
fn listen_takes_a_unix_socket_and_may_be_given_more_than_once() {
    let config = ServerConfig::try_parse_from([
        "graftwood-server",
        "--listen",
        "unix:/run/graftwood/a.sock",
        "--listen",
        "127.0.0.1:0",
    ])
    .unwrap();
    assert_eq!(
        config.listen,
        vec![
            Listen::Unix("/run/graftwood/a.sock".into()),
            Listen::Tcp("127.0.0.1:0".parse().unwrap())
        ]
    );
    assert_eq!(config.listen[0].to_string(), "unix:/run/graftwood/a.sock");
    assert_eq!(config.listen[1].to_string(), "127.0.0.1:0");
    assert!(ServerConfig::try_parse_from(["graftwood-server", "--listen", "unix:"]).is_err());
    assert!(!config.allow_remote_clients);
}

#[test]
fn the_ref_page_maximum_defaults_to_a_thousand_and_must_be_positive() {
    assert_eq!(ServerConfig::default().max_ref_page, 1_000);
    let config =
        ServerConfig::try_parse_from(["graftwood-server", "--max-ref-page", "25"]).unwrap();
    assert_eq!(config.max_ref_page, 25);
    assert!(ServerConfig::try_parse_from(["graftwood-server", "--max-ref-page", "0"]).is_err());
}
