//! TLS for TCP listeners, with certificates read from PEM files.

use std::io;
use std::path::Path;
use std::sync::Arc;

use rustls::ServerConfig;
use rustls_pki_types::pem::PemObject;
use rustls_pki_types::{CertificateDer, PrivateKeyDer};
pub use tokio_rustls::TlsAcceptor;

fn invalid(message: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.into())
}

/// Build an acceptor from a PEM certificate chain and a PEM private key.
/// TLS 1.2 and 1.3 are offered, with no client certificates required.
pub fn acceptor_from_pem(cert_chain: &Path, private_key: &Path) -> io::Result<TlsAcceptor> {
    let certs = CertificateDer::pem_file_iter(cert_chain)
        .map_err(|e| invalid(format!("{}: {e}", cert_chain.display())))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| invalid(format!("{}: {e}", cert_chain.display())))?;
    if certs.is_empty() {
        return Err(invalid(format!(
            "{}: no certificates found",
            cert_chain.display()
        )));
    }
    let key = PrivateKeyDer::from_pem_file(private_key)
        .map_err(|e| invalid(format!("{}: {e}", private_key.display())))?;
    acceptor(certs, key)
}

/// Build an acceptor from a certificate chain and key already in memory.
pub fn acceptor(
    certs: Vec<CertificateDer<'static>>,
    key: PrivateKeyDer<'static>,
) -> io::Result<TlsAcceptor> {
    let config = ServerConfig::builder_with_provider(Arc::new(provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| invalid(e.to_string()))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| invalid(format!("the certificate and key do not work together: {e}")))?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

/// The `ring` crypto provider. rustls marks it deprecated because it lacks
/// post-quantum key exchange; the alternative, aws-lc-rs, brings a C build
/// into every platform we release for (ADR 0021). Revisit when that changes.
#[allow(deprecated)]
pub(crate) fn provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}
