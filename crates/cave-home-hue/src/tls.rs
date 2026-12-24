// SPDX-License-Identifier: Apache-2.0
//! Who is at the other end of a connection to a bridge.
//!
//! A bridge has a certificate that no authority known to this computer has
//! signed. Home Assistant accepts any for that reason
//! (`components/hue/config_flow.py`, release 2026.5.2). Here the certificate is
//! remembered when the bridge is paired, and from then on nothing else is
//! accepted: the key of the home goes to that bridge or to nobody.
//!
//! What a certificate says is not looked at, only that it is the same one, and
//! that the other end has its private key.

use cave_home_tls_provider::SIGNATURES;
pub use cave_home_tls_provider::provider;
use parking_lot::Mutex;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, Error, SignatureScheme};
use std::fmt;
use std::str::FromStr;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// What a certificate is told by from all others: the SHA-256 of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    fn of(certificate: &CertificateDer<'_>) -> Self {
        let digest = ring::digest::digest(&ring::digest::SHA256, certificate);
        let mut bytes = [0; 32];
        bytes.copy_from_slice(digest.as_ref());
        Self(bytes)
    }
}

/// 64 hexadecimal digits.
impl fmt::Display for Fingerprint {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

/// The text is no fingerprint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NoFingerprint;

impl FromStr for Fingerprint {
    type Err = NoFingerprint;

    fn from_str(text: &str) -> Result<Self, NoFingerprint> {
        let mut bytes = [0; 32];
        if text.len() != 64 || !text.bytes().all(|digit| digit.is_ascii_hexdigit()) {
            return Err(NoFingerprint);
        }
        for (place, byte) in bytes.iter_mut().enumerate() {
            let digits = text.get(2 * place..2 * place + 2).ok_or(NoFingerprint)?;
            *byte = u8::from_str_radix(digits, 16).map_err(|_| NoFingerprint)?;
        }
        Ok(Self(bytes))
    }
}

/// The certificate a bridge has to have.
#[derive(Debug)]
pub struct BridgeCertificate {
    expected: Mutex<Option<Fingerprint>>,
    is_other: AtomicBool,
    algorithms: WebPkiSupportedAlgorithms,
}

impl BridgeCertificate {
    /// For pairing: the one that comes first, and no other after it.
    #[must_use]
    pub fn first() -> Arc<Self> {
        Self::new(None)
    }

    /// The one that was remembered.
    #[must_use]
    pub fn known(fingerprint: Fingerprint) -> Arc<Self> {
        Self::new(Some(fingerprint))
    }

    fn new(expected: Option<Fingerprint>) -> Arc<Self> {
        Arc::new(Self {
            expected: Mutex::new(expected),
            is_other: AtomicBool::new(false),
            algorithms: SIGNATURES,
        })
    }

    /// The one to remember, `None` if there has been no connection yet.
    #[must_use]
    pub fn fingerprint(&self) -> Option<Fingerprint> {
        *self.expected.lock()
    }

    /// Whether the last connection was refused because the other end has
    /// another certificate.
    #[must_use]
    pub fn is_other(&self) -> bool {
        self.is_other.load(Ordering::Relaxed)
    }

    /// The settings of a client that talks to the bridge with this
    /// certificate.
    pub(crate) fn client(self: &Arc<Self>) -> Result<ClientConfig, Error> {
        let config = ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(self.clone())
            .with_no_client_auth();
        Ok(config)
    }
}

impl ServerCertVerifier for BridgeCertificate {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let found = Fingerprint::of(certificate);
        let is_other = *self.expected.lock().get_or_insert(found) != found;
        self.is_other.store(is_other, Ordering::Relaxed);
        if is_other {
            let refused = CertificateError::ApplicationVerificationFailure;
            return Err(Error::InvalidCertificate(refused));
        }
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, certificate, signature, &self.algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, certificate, signature, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fingerprint_is_read_as_it_is_written() {
        let found = Fingerprint::of(&CertificateDer::from(vec![1, 2, 3]));
        assert_eq!(found.to_string().len(), 64);
        assert_eq!(found.to_string().parse(), Ok(found));
        assert_eq!("+1".repeat(32).parse::<Fingerprint>(), Err(NoFingerprint));
    }
}
