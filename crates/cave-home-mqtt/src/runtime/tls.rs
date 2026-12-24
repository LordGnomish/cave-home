//! TLS acceptor construction (rustls over the `ring` crypto provider).

use std::io::{self, ErrorKind};
use std::sync::Arc;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::pem::{self, PemObject};
use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};

pub use cave_home_tls_provider::provider as ring_provider;

/// Build a [`TlsAcceptor`] from a PEM certificate chain and private key.
///
/// # Errors
/// Fails if the PEM is malformed, carries no certificate or key, or the
/// resulting rustls configuration is invalid.
pub fn acceptor_from_pem(cert_pem: &str, key_pem: &str) -> io::Result<TlsAcceptor> {
    let malformed = |error: pem::Error| io::Error::new(ErrorKind::InvalidData, error);
    let certs = CertificateDer::pem_slice_iter(cert_pem.as_bytes())
        .collect::<Result<Vec<_>, _>>()
        .map_err(malformed)?;
    if certs.is_empty() {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "no certificates in PEM",
        ));
    }
    let key = PrivateKeyDer::from_pem_slice(key_pem.as_bytes()).map_err(|error| match error {
        pem::Error::NoItemsFound => {
            io::Error::new(ErrorKind::InvalidInput, "no private key in PEM")
        }
        error => malformed(error),
    })?;

    let config = ServerConfig::builder_with_provider(ring_provider())
        .with_safe_default_protocol_versions()
        .map_err(|e| io::Error::new(ErrorKind::InvalidInput, e.to_string()))?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| io::Error::new(ErrorKind::InvalidInput, e.to_string()))?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}
