// SPDX-License-Identifier: Apache-2.0
//! Who is at the other end of a connection to a System Access Point.
//!
//! An access point has a certificate that it has made itself, so no authority
//! known to this computer has signed it. It is remembered at the first
//! connection, or given by whoever sets the home up, and from then on nothing
//! else is accepted: the name and the password of the home go to that access
//! point or to nobody.
//!
//! What a certificate says is not looked at, only that it is the same one, and
//! that the other end has its private key.

use parking_lot::Mutex;
use ring::rand::SecureRandom as _;
use rustls::client::Resumption;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{
    CryptoProvider, GetRandomFailed, KeyProvider, SecureRandom, WebPkiSupportedAlgorithms,
    verify_tls12_signature, verify_tls13_signature,
};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, ServerName, UnixTime};
use rustls::sign::SigningKey;
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, Error, SignatureScheme};
use std::fmt;
use std::str::FromStr;
use std::sync::Arc;
use webpki::ring as algorithms;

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
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
#[error("a fingerprint has 64 digits, 0 to 9 and a to f")]
pub struct NoFingerprint;

/// Also with colons between the bytes and in capital letters, as browsers show
/// it.
impl FromStr for Fingerprint {
    type Err = NoFingerprint;

    fn from_str(text: &str) -> Result<Self, NoFingerprint> {
        let text = text.trim().replace(':', "");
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

/// The certificate an access point has to have.
#[derive(Debug)]
pub struct AccessPointCertificate {
    seen: Mutex<Seen>,
    algorithms: WebPkiSupportedAlgorithms,
}

#[derive(Debug, Clone, Copy)]
struct Seen {
    /// The one that is accepted, `None` before the first connection.
    expected: Option<Fingerprint>,
    /// Whether that one is known for good. The one of a first connection is
    /// not, until the access point has taken the name and the password.
    is_settled: bool,
    /// The one of the last connection.
    last: Option<Fingerprint>,
    /// Whether that was another one, since somebody tried last.
    is_other: bool,
}

impl AccessPointCertificate {
    /// The one that is `known`, or the one that comes first.
    #[must_use]
    pub fn new(known: Option<Fingerprint>) -> Arc<Self> {
        Arc::new(Self {
            seen: Mutex::new(Seen {
                expected: known,
                is_settled: known.is_some(),
                last: None,
                is_other: false,
            }),
            algorithms: ALGORITHMS,
        })
    }

    /// The certificate at the other end of the last connection, whether it was
    /// accepted or not.
    #[must_use]
    pub fn last(&self) -> Option<Fingerprint> {
        self.seen.lock().last
    }

    /// Whether the last attempt has failed because the other end has another
    /// certificate.
    #[must_use]
    pub fn is_other(&self) -> bool {
        self.seen.lock().is_other
    }

    /// The access point has taken the name and the password: the certificate
    /// is known for good. Returns it if that is new.
    ///
    /// # Errors
    /// Nobody has seen a certificate yet.
    pub(crate) fn settle(&self) -> Result<Option<Fingerprint>, NoFingerprint> {
        let mut seen = self.seen.lock();
        let expected = seen.expected.ok_or(NoFingerprint)?;
        let is_new = !std::mem::replace(&mut seen.is_settled, true);
        drop(seen);
        Ok(is_new.then_some(expected))
    }

    /// Somebody tries to connect from here on.
    pub(crate) fn try_again(&self) {
        self.seen.lock().is_other = false;
    }

    /// The first connection has come to nothing, so another one may be the
    /// first.
    pub(crate) fn start_again(&self) {
        let mut seen = self.seen.lock();
        if !seen.is_settled {
            seen.expected = None;
        }
    }

    /// The settings of a client that talks to the access point with this
    /// certificate.
    pub(crate) fn client(self: &Arc<Self>) -> Result<ClientConfig, Error> {
        let mut config = ClientConfig::builder_with_provider(provider())
            .with_safe_default_protocol_versions()?
            .dangerous()
            .with_custom_certificate_verifier(self.clone())
            .with_no_client_auth();
        // Every connection shows its certificate.
        config.resumption = Resumption::disabled();
        Ok(config)
    }
}

impl ServerCertVerifier for AccessPointCertificate {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let found = Fingerprint::of(certificate);
        let is_other = {
            let mut seen = self.seen.lock();
            seen.last = Some(found);
            seen.is_other = *seen.expected.get_or_insert(found) != found;
            seen.is_other
        };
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

/// What rustls does its arithmetic with: *ring*, which the whole workspace
/// uses. For whoever is at the other end in a test as well.
///
/// It is put together here because rustls 0.23.49 has marked every shorter way
/// to it as deprecated, in favour of a library that needs a C compiler.
#[must_use]
pub fn provider() -> Arc<CryptoProvider> {
    Arc::new(CryptoProvider {
        cipher_suites: rustls::crypto::ring::DEFAULT_CIPHER_SUITES.to_vec(),
        kx_groups: rustls::crypto::ring::ALL_KX_GROUPS.to_vec(),
        signature_verification_algorithms: ALGORITHMS,
        secure_random: &Ring,
        key_provider: &Ring,
    })
}

#[derive(Debug)]
struct Ring;

impl SecureRandom for Ring {
    fn fill(&self, bytes: &mut [u8]) -> Result<(), GetRandomFailed> {
        ring::rand::SystemRandom::new()
            .fill(bytes)
            .map_err(|_| GetRandomFailed)
    }
}

impl KeyProvider for Ring {
    fn load_private_key(&self, key: PrivateKeyDer<'static>) -> Result<Arc<dyn SigningKey>, Error> {
        rustls::crypto::ring::sign::any_supported_type(&key)
    }
}

/// The signatures an access point may use: elliptic curves and RSA.
static ALGORITHMS: WebPkiSupportedAlgorithms = WebPkiSupportedAlgorithms {
    all: &[
        algorithms::ECDSA_P256_SHA256,
        algorithms::ECDSA_P256_SHA384,
        algorithms::ECDSA_P384_SHA256,
        algorithms::ECDSA_P384_SHA384,
        algorithms::ED25519,
        algorithms::RSA_PSS_2048_8192_SHA256_LEGACY_KEY,
        algorithms::RSA_PSS_2048_8192_SHA384_LEGACY_KEY,
        algorithms::RSA_PSS_2048_8192_SHA512_LEGACY_KEY,
        algorithms::RSA_PKCS1_2048_8192_SHA256,
        algorithms::RSA_PKCS1_2048_8192_SHA384,
        algorithms::RSA_PKCS1_2048_8192_SHA512,
    ],
    mapping: &[
        // In TLS 1.2 the name of a signature does not say which curve it is on.
        (
            SignatureScheme::ECDSA_NISTP256_SHA256,
            &[algorithms::ECDSA_P256_SHA256, algorithms::ECDSA_P384_SHA256],
        ),
        (
            SignatureScheme::ECDSA_NISTP384_SHA384,
            &[algorithms::ECDSA_P384_SHA384, algorithms::ECDSA_P256_SHA384],
        ),
        (SignatureScheme::ED25519, &[algorithms::ED25519]),
        (
            SignatureScheme::RSA_PSS_SHA256,
            &[algorithms::RSA_PSS_2048_8192_SHA256_LEGACY_KEY],
        ),
        (
            SignatureScheme::RSA_PSS_SHA384,
            &[algorithms::RSA_PSS_2048_8192_SHA384_LEGACY_KEY],
        ),
        (
            SignatureScheme::RSA_PSS_SHA512,
            &[algorithms::RSA_PSS_2048_8192_SHA512_LEGACY_KEY],
        ),
        (
            SignatureScheme::RSA_PKCS1_SHA256,
            &[algorithms::RSA_PKCS1_2048_8192_SHA256],
        ),
        (
            SignatureScheme::RSA_PKCS1_SHA384,
            &[algorithms::RSA_PKCS1_2048_8192_SHA384],
        ),
        (
            SignatureScheme::RSA_PKCS1_SHA512,
            &[algorithms::RSA_PKCS1_2048_8192_SHA512],
        ),
    ],
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nobody_is_remembered_who_has_shown_no_certificate() {
        let nobody = AccessPointCertificate::new(None);
        assert_eq!(nobody.settle(), Err(NoFingerprint));
        assert!(!nobody.seen.lock().is_settled);
    }

    #[test]
    fn a_fingerprint_is_read_as_it_is_written() {
        let found = Fingerprint::of(&CertificateDer::from(vec![1, 2, 3]));
        let text = found.to_string();
        assert_eq!(text.len(), 64);
        assert_eq!(text.parse(), Ok(found));
        let pairs: Vec<_> = text
            .as_bytes()
            .chunks(2)
            .map(String::from_utf8_lossy)
            .collect();
        assert_eq!(pairs.join(":").to_uppercase().parse(), Ok(found));
        assert_eq!("+1".repeat(32).parse::<Fingerprint>(), Err(NoFingerprint));
        assert_eq!("ab".parse::<Fingerprint>(), Err(NoFingerprint));
    }
}
