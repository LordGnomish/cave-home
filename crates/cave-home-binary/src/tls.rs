// SPDX-License-Identifier: Apache-2.0
//! TLS termination for the apiserver listener (`tls` feature).
//!
//! Behavioural reference: the K3s/Kubernetes apiserver serves on `:6443` over
//! TLS, and authenticates clients by their certificate (mTLS) when a client CA
//! is configured. This module loads a PEM server certificate + key (and an
//! optional client-CA bundle) into a rustls [`ServerConfig`], from which
//! [`crate::server`] builds a [`tokio_rustls::TlsAcceptor`] and wraps each
//! accepted TCP connection before the HTTP handler ever sees bytes.
//!
//! The crypto provider is `ring` (the offline-buildable backend
//! cave-home-unifi already uses), installed explicitly so this works regardless
//! of any process-wide default provider state.
//!
//! Loading is pure file-I/O + parsing, so [`load_server_config`] is testable
//! against on-disk PEM (the tests generate a throwaway self-signed pair rather
//! than checking key material into the tree).

use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use rustls::server::WebPkiClientVerifier;
use rustls::{RootCertStore, ServerConfig};
use tokio_rustls::TlsAcceptor;

/// Where to find the apiserver's TLS material on disk.
///
/// `client_ca` is optional: present → the listener requires and verifies a
/// client certificate (mTLS); absent → server-auth TLS only.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TlsConfig {
    /// PEM file with the server certificate chain (leaf first).
    pub cert: PathBuf,
    /// PEM file with the server private key (PKCS#8, PKCS#1 or SEC1).
    pub key: PathBuf,
    /// Optional PEM bundle of CAs that client certificates must chain to. Its
    /// presence switches the listener into mutual-TLS mode.
    pub client_ca: Option<PathBuf>,
}

impl TlsConfig {
    /// A server-auth-only config (no client-certificate requirement).
    #[must_use]
    pub fn new(cert: impl Into<PathBuf>, key: impl Into<PathBuf>) -> Self {
        Self {
            cert: cert.into(),
            key: key.into(),
            client_ca: None,
        }
    }

    /// Add a client-CA bundle, switching the listener into mutual-TLS mode.
    #[must_use]
    pub fn with_client_ca(mut self, ca: impl Into<PathBuf>) -> Self {
        self.client_ca = Some(ca.into());
        self
    }

    /// Whether this config requests mutual TLS (a client CA is configured).
    #[must_use]
    pub const fn is_mutual(&self) -> bool {
        self.client_ca.is_some()
    }
}

/// Why building the TLS server config failed.
#[derive(Debug)]
pub enum TlsError {
    /// A PEM file could not be opened or read.
    Io(PathBuf, std::io::Error),
    /// The certificate file held no certificates.
    NoCertificates(PathBuf),
    /// The key file held no usable private key.
    NoPrivateKey(PathBuf),
    /// The client-CA bundle held no usable anchors.
    NoClientCaAnchors(PathBuf),
    /// rustls rejected the assembled configuration.
    Rustls(String),
}

impl std::fmt::Display for TlsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Io(p, e) => write!(f, "reading {}: {e}", p.display()),
            Self::NoCertificates(p) => write!(f, "no certificates in {}", p.display()),
            Self::NoPrivateKey(p) => write!(f, "no private key in {}", p.display()),
            Self::NoClientCaAnchors(p) => write!(f, "no usable CA certificates in {}", p.display()),
            Self::Rustls(e) => write!(f, "rustls configuration error: {e}"),
        }
    }
}

impl std::error::Error for TlsError {}

impl From<TlsError> for std::io::Error {
    fn from(e: TlsError) -> Self {
        Self::new(std::io::ErrorKind::InvalidInput, e.to_string())
    }
}

/// Open `path` as a buffered reader, mapping I/O failure onto [`TlsError::Io`].
fn open(path: &Path) -> Result<BufReader<File>, TlsError> {
    File::open(path)
        .map(BufReader::new)
        .map_err(|e| TlsError::Io(path.to_path_buf(), e))
}

/// Read the certificate chain from a PEM file (leaf first).
fn load_certs(path: &Path) -> Result<Vec<rustls::pki_types::CertificateDer<'static>>, TlsError> {
    let mut reader = open(path)?;
    let certs: Vec<_> = rustls_pemfile::certs(&mut reader)
        .collect::<Result<_, _>>()
        .map_err(|e| TlsError::Io(path.to_path_buf(), e))?;
    if certs.is_empty() {
        return Err(TlsError::NoCertificates(path.to_path_buf()));
    }
    Ok(certs)
}

/// Read the single private key from a PEM file.
fn load_key(path: &Path) -> Result<rustls::pki_types::PrivateKeyDer<'static>, TlsError> {
    let mut reader = open(path)?;
    rustls_pemfile::private_key(&mut reader)
        .map_err(|e| TlsError::Io(path.to_path_buf(), e))?
        .ok_or_else(|| TlsError::NoPrivateKey(path.to_path_buf()))
}

/// The crypto provider every rustls configuration of this crate is built
/// with: the ring provider of rustls.
///
/// rustls marks this constructor as deprecated since 0.23.48 ("no support for
/// post-quantum algorithms") and has no other constructor for the ring
/// provider before 0.24, where the provider moves to a crate of its own.
#[must_use]
#[expect(
    deprecated,
    reason = "the only constructor of the ring provider in rustls 0.23"
)]
pub fn ring_provider() -> Arc<rustls::crypto::CryptoProvider> {
    Arc::new(rustls::crypto::ring::default_provider())
}

/// Build a [`RootCertStore`] of client-CA anchors from a PEM bundle (for mTLS).
fn load_client_roots(path: &Path) -> Result<RootCertStore, TlsError> {
    let anchors = load_certs(path)?;
    let mut roots = RootCertStore::empty();
    let (added, _ignored) = roots.add_parsable_certificates(anchors);
    if added == 0 {
        return Err(TlsError::NoClientCaAnchors(path.to_path_buf()));
    }
    Ok(roots)
}

/// Build the rustls [`ServerConfig`] for the apiserver listener from `cfg`.
///
/// Server-auth TLS always; mutual TLS additionally when `cfg.client_ca` is set
/// (the listener then requires and verifies a client certificate).
///
/// # Errors
/// [`TlsError`] if any PEM file is missing/empty/unparsable or rustls rejects
/// the assembled configuration.
pub fn load_server_config(cfg: &TlsConfig) -> Result<Arc<ServerConfig>, TlsError> {
    let certs = load_certs(&cfg.cert)?;
    let key = load_key(&cfg.key)?;

    let provider = ring_provider();
    let builder = ServerConfig::builder_with_provider(Arc::clone(&provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| TlsError::Rustls(e.to_string()))?;

    let config = if let Some(ca) = &cfg.client_ca {
        let roots = load_client_roots(ca)?;
        let verifier = WebPkiClientVerifier::builder_with_provider(Arc::new(roots), provider)
            .build()
            .map_err(|e| TlsError::Rustls(e.to_string()))?;
        builder
            .with_client_cert_verifier(verifier)
            .with_single_cert(certs, key)
            .map_err(|e| TlsError::Rustls(e.to_string()))?
    } else {
        builder
            .with_no_client_auth()
            .with_single_cert(certs, key)
            .map_err(|e| TlsError::Rustls(e.to_string()))?
    };

    Ok(Arc::new(config))
}

/// Build a [`TlsAcceptor`] for the apiserver listener from `cfg`.
///
/// # Errors
/// Propagates [`load_server_config`] failures.
pub fn acceptor(cfg: &TlsConfig) -> Result<TlsAcceptor, TlsError> {
    Ok(TlsAcceptor::from(load_server_config(cfg)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// Generate a throwaway self-signed cert+key pair and write them to two
    /// temp files; return the paths (and the temp dir, kept alive by the caller).
    fn self_signed(
        dir: &Path,
        sans: &[&str],
    ) -> Result<(PathBuf, PathBuf), Box<dyn std::error::Error>> {
        let subjects: Vec<String> = sans.iter().map(|s| (*s).to_string()).collect();
        let key = rcgen::generate_simple_self_signed(subjects)?;
        let cert_path = dir.join("tls.crt");
        let key_path = dir.join("tls.key");
        std::fs::write(&cert_path, key.cert.pem())?;
        std::fs::write(&key_path, key.key_pair.serialize_pem())?;
        Ok((cert_path, key_path))
    }

    fn tmpdir() -> std::io::Result<PathBuf> {
        let d = std::env::temp_dir().join(format!("cavehome-tls-{}", std::process::id()));
        let d = d.join(format!("{:?}", std::time::SystemTime::now()));
        std::fs::create_dir_all(&d)?;
        Ok(d)
    }

    #[test]
    fn tlsconfig_tracks_mutual_mode() {
        let c = TlsConfig::new("/c", "/k");
        assert!(!c.is_mutual());
        let m = c.with_client_ca("/ca");
        assert!(m.is_mutual());
        assert_eq!(m.client_ca.as_deref(), Some(Path::new("/ca")));
    }

    #[test]
    fn loads_a_server_config_from_self_signed_pem() -> TestResult {
        let dir = tmpdir()?;
        let (cert, key) = self_signed(&dir, &["localhost"])?;
        let cfg = TlsConfig::new(cert, key);
        assert!(!cfg.is_mutual());
        // A server-auth config builds from a valid leaf cert + key.
        load_server_config(&cfg)?;
        Ok(())
    }

    #[test]
    fn the_server_config_offers_the_ring_provider_defaults() -> TestResult {
        let dir = tmpdir()?;
        let (cert, key) = self_signed(&dir, &["localhost"])?;
        let config = load_server_config(&TlsConfig::new(cert, key))?;
        let provider = config.crypto_provider();
        let groups: Vec<_> = provider.kx_groups.iter().map(|g| g.name()).collect();
        let ring_groups: Vec<_> = rustls::crypto::ring::DEFAULT_KX_GROUPS
            .iter()
            .map(|g| g.name())
            .collect();
        assert_eq!(groups, ring_groups);
        assert_eq!(
            provider.cipher_suites,
            rustls::crypto::ring::DEFAULT_CIPHER_SUITES
        );
        Ok(())
    }

    #[test]
    fn loads_a_mutual_tls_config_with_a_client_ca() -> TestResult {
        let dir = tmpdir()?;
        let (cert, key) = self_signed(&dir, &["localhost"])?;
        // Reuse the same self-signed cert as a (degenerate) client CA bundle —
        // it parses into one anchor, which is all the verifier needs to build.
        // The mTLS branch of load_server_config (client-cert verifier) must build.
        let cfg = TlsConfig::new(cert.clone(), key).with_client_ca(cert);
        assert!(cfg.is_mutual());
        load_server_config(&cfg)?;
        Ok(())
    }

    #[test]
    fn missing_cert_file_is_an_io_error() -> TestResult {
        let dir = tmpdir()?;
        let (_cert, key) = self_signed(&dir, &["localhost"])?;
        let cfg = TlsConfig::new(dir.join("does-not-exist.crt"), key);
        let err = load_server_config(&cfg)
            .err()
            .ok_or("a missing cert file was accepted")?;
        assert!(matches!(err, TlsError::Io(_, _)), "got {err:?}");
        Ok(())
    }

    #[test]
    fn empty_cert_file_reports_no_certificates() -> TestResult {
        let dir = tmpdir()?;
        let (_cert, key) = self_signed(&dir, &["localhost"])?;
        let empty = dir.join("empty.crt");
        std::fs::write(&empty, b"# no certs here\n")?;
        let cfg = TlsConfig::new(empty.clone(), key);
        let err = load_server_config(&cfg)
            .err()
            .ok_or("an empty cert file was accepted")?;
        assert!(
            matches!(&err, TlsError::NoCertificates(p) if *p == empty),
            "got {err:?}"
        );
        Ok(())
    }

    #[test]
    fn an_acceptor_is_constructible_from_a_valid_config() -> TestResult {
        let dir = tmpdir()?;
        let (cert, key) = self_signed(&dir, &["localhost"])?;
        let cfg = TlsConfig::new(cert, key);
        assert!(
            acceptor(&cfg).is_ok(),
            "acceptor builds from valid material"
        );
        Ok(())
    }
}
