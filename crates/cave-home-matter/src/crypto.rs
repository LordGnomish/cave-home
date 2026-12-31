// SPDX-License-Identifier: Apache-2.0
//! The cryptography of Matter (core specification, chapter 3), as the crates of
//! `RustCrypto` have it. What is here gives it the shapes the protocol uses.

use crate::error::MatterError;
use aes::Aes128;
use ccm::Ccm;
use ccm::aead::{Aead, KeyInit, Payload};
use ccm::consts::{U13, U16};
use hkdf::Hkdf;
use p256::ecdsa::signature::{Signer, Verifier};
use p256::ecdsa::{Signature, SigningKey, VerifyingKey};
use p256::elliptic_curve::Generate;
use rand::RngCore;
use rand::rngs::OsRng;
use sha2::{Digest, Sha256};
use std::fmt;

/// A key two sides share.
pub type Key = [u8; 16];
/// What makes each sealed text another one, also with the same key.
pub type Nonce = [u8; 13];
/// A signature: two numbers of 32 bytes.
pub type SignatureBytes = [u8; 64];

/// How much longer a sealed text is.
pub const SEAL: usize = 16;

type Sealing = Ccm<Aes128, U16, U13>;

fn failed(what: &str) -> MatterError {
    MatterError::Crypto(what.to_owned())
}

/// `N` bytes nobody can guess.
#[must_use]
pub fn random<const N: usize>() -> [u8; N] {
    let mut bytes = [0; N];
    OsRng.fill_bytes(&mut bytes);
    bytes
}

/// SHA-256 of `parts`, one behind the other.
#[must_use]
pub fn hash(parts: &[&[u8]]) -> [u8; 32] {
    let mut hash = Sha256::new();
    for part in parts {
        hash.update(part);
    }
    hash.finalize().into()
}

/// `N` bytes of key from `secret` (HKDF-SHA256).
///
/// # Errors
/// There cannot be so many.
pub fn derive<const N: usize>(
    secret: &[u8],
    salt: &[u8],
    info: &[u8],
) -> Result<[u8; N], MatterError> {
    let mut key = [0; N];
    Hkdf::<Sha256>::new(Some(salt), secret)
        .expand(info, &mut key)
        .map_err(|_| failed("a key cannot be that long"))?;
    Ok(key)
}

/// Seal `plain` with `key`. Whoever opens it knows that `known`, which travels
/// openly, is what it was.
///
/// # Errors
/// `plain` is too long.
pub fn seal(key: &Key, nonce: &Nonce, known: &[u8], plain: &[u8]) -> Result<Vec<u8>, MatterError> {
    let (msg, aad) = (plain, known);
    Sealing::new(key.into())
        .encrypt(nonce.into(), Payload { msg, aad })
        .map_err(|_| failed("the text cannot be sealed"))
}

/// Open what [`seal`] has made with the same key.
///
/// # Errors
/// It was sealed with something else, or has been changed.
pub fn open(key: &Key, nonce: &Nonce, known: &[u8], sealed: &[u8]) -> Result<Vec<u8>, MatterError> {
    let (msg, aad) = (sealed, known);
    Sealing::new(key.into())
        .decrypt(nonce.into(), Payload { msg, aad })
        .map_err(|_| failed("the text cannot be opened"))
}

/// The key that everybody may know: a point on the curve P-256.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PublicKey([u8; 65]);

impl fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [_, first, second, ..] = self.0;
        write!(f, "PublicKey({first:02x}{second:02x}…)")
    }
}

impl PublicKey {
    /// # Errors
    /// `bytes` is no point of the curve, or not in the long form.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self, MatterError> {
        let long: [u8; 65] = bytes.try_into().map_err(|_| failed("this is no key"))?;
        VerifyingKey::from_sec1_bytes(&long).map_err(|_| failed("this is no key"))?;
        Ok(Self(long))
    }

    #[must_use]
    pub const fn as_bytes(&self) -> &[u8; 65] {
        &self.0
    }

    /// Whether `signature` is that of this key for `text`.
    ///
    /// # Errors
    /// It is not.
    pub fn verify(&self, text: &[u8], signature: &[u8]) -> Result<(), MatterError> {
        let wrong = |_| failed("the signature is not the right one");
        let key = VerifyingKey::from_sec1_bytes(&self.0).map_err(wrong)?;
        let signature = Signature::from_slice(signature).map_err(wrong)?;
        key.verify(text, &signature).map_err(wrong)
    }

    /// The short name of this key: the first 20 bytes of a hash (SHA-1 in most
    /// certificates; which one is up to whoever makes the certificate, RFC
    /// 5280, 4.2.1.2).
    #[must_use]
    pub fn short_name(&self) -> [u8; 20] {
        let mut name = [0; 20];
        name.copy_from_slice(&hash(&[&self.0])[..20]);
        name
    }
}

/// A key of our own: one half for everybody, and one for nobody.
#[derive(Clone)]
pub struct KeyPair {
    secret: SigningKey,
    public: PublicKey,
}

/// Only the half that everybody may see.
impl fmt::Debug for KeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("KeyPair").field(&self.public).finish()
    }
}

impl KeyPair {
    #[must_use]
    pub fn generate() -> Self {
        Self::new(SigningKey::generate())
    }

    fn new(secret: SigningKey) -> Self {
        let mut public = [0; 65];
        public.copy_from_slice(secret.verifying_key().to_sec1_point(false).as_bytes());
        Self {
            secret,
            public: PublicKey(public),
        }
    }

    /// The pair with this [`secret`](Self::secret).
    ///
    /// # Errors
    /// There is none.
    pub fn from_secret(secret: &[u8; 32]) -> Result<Self, MatterError> {
        SigningKey::from_slice(secret)
            .map(Self::new)
            .map_err(|_| failed("this is no key"))
    }

    /// The half for nobody. It is for the file of the home and for nothing
    /// else.
    #[must_use]
    pub fn secret(&self) -> [u8; 32] {
        self.secret.to_bytes().into()
    }

    #[must_use]
    pub const fn public(&self) -> &PublicKey {
        &self.public
    }

    /// The signature of this key for `text`.
    ///
    /// # Errors
    /// There is none, which has a chance of one in 2^256.
    pub fn sign(&self, text: &[u8]) -> Result<SignatureBytes, MatterError> {
        let signature: Signature = self
            .secret
            .try_sign(text)
            .map_err(|_| failed("the text cannot be signed"))?;
        Ok(signature.to_bytes().into())
    }

    /// What only the owners of this key and of `other` can work out.
    ///
    /// # Errors
    /// `other` is no key.
    pub fn agree(&self, other: &PublicKey) -> Result<[u8; 32], MatterError> {
        let other =
            p256::PublicKey::from_sec1_bytes(&other.0).map_err(|_| failed("this is no key"))?;
        let secret = self.secret.as_nonzero_scalar();
        let shared = p256::ecdh::diffie_hellman(secret, other.as_affine());
        Ok((*shared.raw_secret_bytes()).into())
    }
}
