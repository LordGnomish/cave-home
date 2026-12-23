// SPDX-License-Identifier: Apache-2.0
//! Who is at the other end of a connection to a console.
//!
//! A console has a certificate it has made itself, so no authority known to
//! this computer has signed it (`UniFi Access` API reference, 2.6). Home
//! Assistant accepts any for that reason (`verify_ssl` is off unless a person
//! turns it on, release 2026.5.2). Here the certificate is remembered at the
//! first connection, or given by a person, and from then on nothing else is
//! accepted: the password and the key go to that console or to nobody.
//!
//! What a certificate says is not looked at, only that it is the same one, and
//! that the other end has its private key.

use parking_lot::Mutex;
use ring::rand::SecureRandom as _;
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
use thiserror::Error as ThisError;
use webpki::ring as algorithms;

/// What a certificate is told by from all others: the SHA-256 of it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Fingerprint([u8; 32]);

impl Fingerprint {
    /// That of a certificate in its binary form (DER).
    #[must_use]
    pub fn of(certificate: &[u8]) -> Self {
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
#[derive(Debug, Clone, Copy, PartialEq, Eq, ThisError)]
#[error("a fingerprint has 64 digits from 0 to 9 and A to F, with or without colons between them")]
pub struct NoFingerprint;

/// Reads it as a browser shows it as well, in capital letters and with colons.
impl FromStr for Fingerprint {
    type Err = NoFingerprint;

    fn from_str(text: &str) -> Result<Self, NoFingerprint> {
        let digits = text
            .chars()
            .filter(|digit| !matches!(digit, ':' | ' '))
            .map(|digit| {
                digit
                    .to_digit(16)
                    .and_then(|value| u8::try_from(value).ok())
            })
            .collect::<Option<Vec<u8>>>()
            .ok_or(NoFingerprint)?;
        let bytes: Vec<u8> = digits
            .chunks(2)
            .map(|pair| pair.iter().fold(0, |byte, digit| byte << 4 | digit))
            .collect();
        if digits.len() != 64 {
            return Err(NoFingerprint);
        }
        bytes.try_into().map(Self).map_err(|_| NoFingerprint)
    }
}

/// The certificate a console has to have.
#[derive(Debug)]
pub struct ConsoleCertificate {
    expected: Mutex<Option<Fingerprint>>,
    /// The one of the last connection, if that was refused for it.
    other: Mutex<Option<Fingerprint>>,
}

impl ConsoleCertificate {
    /// The one that comes first, and no other after it.
    #[must_use]
    pub fn first() -> Arc<Self> {
        Self::new(None)
    }

    /// One that was remembered, or that a person has given.
    #[must_use]
    pub fn known(fingerprint: Fingerprint) -> Arc<Self> {
        Self::new(Some(fingerprint))
    }

    fn new(expected: Option<Fingerprint>) -> Arc<Self> {
        Arc::new(Self {
            expected: Mutex::new(expected),
            other: Mutex::new(None),
        })
    }

    /// The one to remember, `None` if there has been no connection yet.
    #[must_use]
    pub fn fingerprint(&self) -> Option<Fingerprint> {
        *self.expected.lock()
    }

    /// The certificate the last connection was refused for, `None` if it was
    /// the right one.
    #[must_use]
    pub fn other(&self) -> Option<Fingerprint> {
        *self.other.lock()
    }

    /// The settings of a client that talks to the console with this
    /// certificate.
    pub(crate) fn client(self: &Arc<Self>) -> Result<ClientConfig, Error> {
        client(self.clone())
    }

    /// Refuse every certificate but the expected one.
    fn compare(&self, found: Fingerprint, expected: Option<Fingerprint>) -> Result<(), Error> {
        let is_other = expected.is_some_and(|expected| expected != found);
        *self.other.lock() = is_other.then_some(found);
        if is_other {
            let refused = CertificateError::ApplicationVerificationFailure;
            return Err(Error::InvalidCertificate(refused));
        }
        Ok(())
    }

    /// The other end has shown that it has the private key of `certificate`.
    /// Only now is that worth remembering.
    fn remember(&self, certificate: &CertificateDer<'_>) -> Result<(), Error> {
        let found = Fingerprint::of(certificate);
        let expected = *self.expected.lock().get_or_insert(found);
        self.compare(found, Some(expected))
    }
}

/// The settings of a client that goes by what `verifier` says.
///
/// # Errors
/// rustls cannot be used this way.
pub(crate) fn client(verifier: Arc<dyn ServerCertVerifier>) -> Result<ClientConfig, Error> {
    let config = ClientConfig::builder_with_provider(provider())
        .with_safe_default_protocol_versions()?
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth();
    Ok(config)
}

impl ServerCertVerifier for ConsoleCertificate {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _name: &ServerName<'_>,
        _ocsp: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, Error> {
        let expected = self.fingerprint();
        self.compare(Fingerprint::of(certificate), expected)?;
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let valid = verify_tls12_signature(message, certificate, signature, &ALGORITHMS)?;
        self.remember(certificate)?;
        Ok(valid)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, Error> {
        let valid = verify_tls13_signature(message, certificate, signature, &ALGORITHMS)?;
        self.remember(certificate)?;
        Ok(valid)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        ALGORITHMS.supported_schemes()
    }
}

/// What rustls does its arithmetic with: *ring*, which the whole workspace
/// uses.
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

/// The signatures a console may use: RSA for the certificate it makes itself,
/// elliptic curves for one that a person has given it.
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
    fn a_fingerprint_is_read_as_it_is_written_and_as_a_browser_shows_it() {
        let found = Fingerprint::of(&[1, 2, 3]);
        let written = found.to_string();
        assert_eq!(written.len(), 64);
        assert_eq!(written.parse(), Ok(found));
        let mut shown = String::new();
        for (place, digit) in written.to_uppercase().char_indices() {
            if place > 0 && place % 2 == 0 {
                shown.push(':');
            }
            shown.push(digit);
        }
        assert_eq!(shown.parse(), Ok(found));
        for text in ["", "01", &"+1".repeat(32), &"0".repeat(63), &"0".repeat(65)] {
            assert_eq!(text.parse::<Fingerprint>(), Err(NoFingerprint), "{text}");
        }
    }

    /// Whoever shows a certificate without having its key is not remembered in
    /// the place of the console.
    #[test]
    fn a_certificate_is_remembered_when_its_owner_has_shown_the_key() -> Result<(), Error> {
        let certificate = ConsoleCertificate::first();
        let shown = CertificateDer::from(vec![1, 2, 3]);
        let name = ServerName::try_from("console.example.net")
            .map_err(|error| Error::General(error.to_string()))?;
        certificate.verify_server_cert(&shown, &[], &name, &[], UnixTime::now())?;
        assert_eq!(certificate.fingerprint(), None);
        certificate.remember(&shown)?;
        assert_eq!(certificate.fingerprint(), Some(Fingerprint::of(&shown)));
        let other = CertificateDer::from(vec![4, 5, 6]);
        assert!(certificate.remember(&other).is_err());
        assert_eq!(certificate.other(), Some(Fingerprint::of(&other)));
        Ok(())
    }
}
