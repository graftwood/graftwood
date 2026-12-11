//! Tests for TLS in the client: certificates are always verified, a CA file
//! replaces the built-in roots, and plain `http://` to another host is refused.
//! The server is a small blocking HTTPS responder with certificates made here.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::Arc;

use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair, KeyUsagePurpose};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};

use super::{ServerClient, Tls, is_loopback};
use crate::Error;
use crate::test_support::scratch;

const VERSION: &str = r#"{"server_version":"1.0.0","protocol_version":[1,7]}"#;

/// A certificate authority.
struct Authority {
    issuer: Issuer<'static, KeyPair>,
    pem: String,
}

fn authority(name: &str) -> Authority {
    let mut params = CertificateParams::new(Vec::new()).unwrap();
    params.distinguished_name.push(DnType::CommonName, name);
    params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    params.key_usages = vec![KeyUsagePurpose::KeyCertSign, KeyUsagePurpose::CrlSign];
    let key = KeyPair::generate().unwrap();
    let certificate = params.self_signed(&key).unwrap();
    Authority {
        pem: certificate.pem(),
        issuer: Issuer::new(params, key),
    }
}

/// A server certificate for `names` from `ca`, valid `valid` (or expired).
fn leaf(
    ca: &Authority,
    names: &[&str],
    expired: bool,
) -> (CertificateDer<'static>, PrivateKeyDer<'static>) {
    let mut params =
        CertificateParams::new(names.iter().map(|n| (*n).to_owned()).collect::<Vec<_>>()).unwrap();
    if expired {
        params.not_before = rcgen::date_time_ymd(2020, 1, 1);
        params.not_after = rcgen::date_time_ymd(2021, 1, 1);
    }
    let key = KeyPair::generate().unwrap();
    let certificate = params.signed_by(&key, &ca.issuer).unwrap();
    (
        certificate.der().clone(),
        PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key.serialize_der())),
    )
}

/// Serves `VERSION` over HTTPS on a loopback port, with `certificate`, and
/// returns its URL.
#[expect(
    deprecated,
    reason = "the test server only needs a working provider, not post-quantum suites"
)]
fn https_server(certificate: (CertificateDer<'static>, PrivateKeyDer<'static>)) -> String {
    let config = rustls::ServerConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .unwrap()
    .with_no_client_auth()
    .with_single_cert(vec![certificate.0], certificate.1)
    .unwrap();
    let config = Arc::new(config);
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "https://127.0.0.1:{}",
        listener.local_addr().unwrap().port()
    );
    std::thread::spawn(move || {
        for tcp in listener.incoming() {
            let tcp = tcp.unwrap();
            let connection = rustls::ServerConnection::new(Arc::clone(&config)).unwrap();
            let mut stream = rustls::StreamOwned::new(connection, tcp);
            let mut head = [0u8; 4096];
            // A failed handshake (an unwanted certificate) ends here.
            if stream.read(&mut head).is_err() {
                continue;
            }
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{VERSION}",
                VERSION.len()
            );
            let _ = stream.flush();
        }
    });
    url
}

fn ca_file(name: &str, pem: &str) -> PathBuf {
    let path = scratch(name).join("ca.pem");
    std::fs::write(&path, pem).unwrap();
    path
}

fn client(url: &str, ca: Option<PathBuf>) -> ServerClient {
    ServerClient::new(url).with_tls(&Tls::new(ca, false))
}

#[test]
fn an_https_server_is_reached_when_its_ca_is_trusted() {
    let ca = authority("test ca");
    let url = https_server(leaf(&ca, &["127.0.0.1", "localhost"], false));
    let info = client(&url, Some(ca_file("tls-trusted", &ca.pem)))
        .info()
        .unwrap();
    assert_eq!(info.server_version, "1.0.0");
}

#[test]
fn a_certificate_from_an_unknown_authority_is_refused() {
    let ca = authority("private ca");
    let url = https_server(leaf(&ca, &["127.0.0.1"], false));
    let error = client(&url, None).info().unwrap_err();
    let Error::Request { message, .. } = &error else {
        panic!("{error}");
    };
    assert!(
        message.to_lowercase().contains("certificate")
            || message.to_lowercase().contains("unknown"),
        "{message}"
    );
}

#[test]
fn an_expired_certificate_is_refused() {
    let ca = authority("test ca");
    let url = https_server(leaf(&ca, &["127.0.0.1"], true));
    let error = client(&url, Some(ca_file("tls-expired", &ca.pem)))
        .info()
        .unwrap_err();
    assert!(matches!(error, Error::Request { .. }), "{error}");
}

#[test]
fn a_certificate_for_another_host_is_refused() {
    let ca = authority("test ca");
    let url = https_server(leaf(&ca, &["other.example"], false));
    let error = client(&url, Some(ca_file("tls-host", &ca.pem)))
        .info()
        .unwrap_err();
    assert!(matches!(error, Error::Request { .. }), "{error}");
}

#[test]
fn a_ca_file_replaces_the_roots_so_another_authority_is_not_trusted() {
    let issuer = authority("the server's ca");
    let other = authority("a different ca");
    let url = https_server(leaf(&issuer, &["127.0.0.1"], false));
    let error = client(&url, Some(ca_file("tls-other", &other.pem)))
        .info()
        .unwrap_err();
    assert!(matches!(error, Error::Request { .. }), "{error}");
}

#[test]
fn a_ca_file_that_cannot_be_used_is_an_error_naming_it() {
    let missing = scratch("tls-missing").join("none.pem");
    let error = client("https://127.0.0.1:1", Some(missing.clone()))
        .info()
        .unwrap_err();
    assert!(
        matches!(&error, Error::BadCaFile { path, .. } if *path == missing),
        "{error}"
    );
    let empty = ca_file("tls-empty", "not a certificate\n");
    let error = client("https://127.0.0.1:1", Some(empty))
        .info()
        .unwrap_err();
    assert!(
        matches!(&error, Error::BadCaFile { message, .. } if message.contains("no certificate")),
        "{error}"
    );
}

#[test]
fn plain_http_to_another_host_is_refused_unless_allowed() {
    let error = client("http://example.com:7878", None).info().unwrap_err();
    assert!(
        matches!(&error, Error::InsecureUrl { url } if url == "http://example.com:7878"),
        "{error}"
    );
    // Allowed, it goes as far as trying to connect (nothing is listening).
    let allowed = ServerClient::new("http://127.0.0.1:1").with_tls(&Tls::new(None, true));
    assert!(matches!(allowed.info(), Err(Error::Request { .. })));
    let other_host_allowed =
        ServerClient::new("http://192.0.2.1:1").with_tls(&Tls::new(None, true));
    assert!(!matches!(
        other_host_allowed.info(),
        Err(Error::InsecureUrl { .. })
    ));
    // Loopback needs no flag.
    assert!(matches!(
        client("http://127.0.0.1:1", None).info(),
        Err(Error::Request { .. })
    ));
}

#[test]
fn loopback_is_this_machine_and_nothing_else() {
    for yes in [
        "http://127.0.0.1:7878",
        "http://localhost",
        "http://LOCALHOST:1/x",
        "http://[::1]:7878",
        "http://127.1.2.3",
    ] {
        assert!(is_loopback(yes), "{yes}");
    }
    for no in [
        "http://example.com",
        "http://10.0.0.1:7878",
        "http://127.0.0.1@evil.example",
        "http://localhost.evil.example",
        "http://[2001:db8::1]:1",
    ] {
        assert!(!is_loopback(no), "{no}");
    }
}
