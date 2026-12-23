// SPDX-License-Identifier: Apache-2.0
//! The certificate a maker puts into each device in the factory (Matter core
//! specification, 6.2): as much of X.509 as that needs.

use crate::crypto::{PublicKey, SignatureBytes};
use crate::der::{self, Reader};
use crate::error::MatterError;

/// `1.3.6.1.4.1.37244.2.`, before 1 for the maker and 2 for the product.
const MATTER: [u8; 9] = [0x2B, 0x06, 0x01, 0x04, 0x01, 0x82, 0xA2, 0x7C, 0x02];
const COMMON_NAME: &[u8] = &[0x55, 0x04, 0x03];
const AUTHORITY: &[u8] = &[0x55, 0x1D, 0x13];
const KEY_NAME: &[u8] = &[0x55, 0x1D, 0x0E];

fn wrong() -> MatterError {
    MatterError::Crypto("this is not a certificate".into())
}

/// A certificate, and what is asked of it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct X509 {
    whole: Vec<u8>,
    signed: Vec<u8>,
    issuer: Vec<u8>,
    subject: Vec<u8>,
    key: PublicKey,
    key_name: Option<Vec<u8>>,
    is_authority: bool,
    signature: SignatureBytes,
}

impl X509 {
    /// # Errors
    /// `bytes` is no certificate, or one with another kind of key.
    pub fn from_der(bytes: &[u8]) -> Result<Self, MatterError> {
        let mut outer = Reader(bytes);
        let whole = outer.expect(der::SEQUENCE)?;
        if !outer.is_done() {
            return Err(wrong());
        }
        let mut parts = whole.inside();
        let signed = parts.expect(der::SEQUENCE)?;
        let algorithm = parts.expect(der::SEQUENCE)?.whole;
        let signature = der::read_signature(parts.expect(der::BITS)?.bits()?)?;

        let mut inside = signed.inside();
        inside.take_if(0xA0)?;
        inside.expect(der::INTEGER)?;
        let same = inside.expect(der::SEQUENCE)?.whole;
        if algorithm != der::algorithm() || same != algorithm {
            return Err(wrong());
        }
        let issuer = inside.expect(der::SEQUENCE)?.whole.to_vec();
        inside.expect(der::SEQUENCE)?;
        let subject = inside.expect(der::SEQUENCE)?.whole.to_vec();
        let key = inside.expect(der::SEQUENCE)?;
        let mut certificate = Self {
            whole: whole.whole.to_vec(),
            signed: signed.whole.to_vec(),
            issuer,
            subject,
            key: PublicKey::from_bytes(der::read_public_key(&key)?)?,
            key_name: None,
            is_authority: false,
            signature,
        };
        while !inside.is_done() {
            let part = inside.read()?;
            if part.tag == 0xA3 {
                certificate.read_extensions(part.inside().expect(der::SEQUENCE)?.inside())?;
            }
        }
        Ok(certificate)
    }

    fn read_extensions(&mut self, mut extensions: Reader<'_>) -> Result<(), MatterError> {
        while !extensions.is_done() {
            let mut parts = extensions.expect(der::SEQUENCE)?.inside();
            let object = parts.expect(der::OBJECT)?.content;
            parts.take_if(der::BOOLEAN)?;
            let content = parts.expect(der::BYTES)?.inside().read()?;
            match object {
                AUTHORITY => {
                    let is_one = content.inside().take_if(der::BOOLEAN)?;
                    self.is_authority = is_one.is_some_and(|is_one| is_one.content != [0]);
                }
                KEY_NAME => self.key_name = Some(content.content.to_vec()),
                _ => {}
            }
        }
        Ok(())
    }

    #[must_use]
    pub fn to_der(&self) -> &[u8] {
        &self.whole
    }

    #[must_use]
    pub const fn key(&self) -> &PublicKey {
        &self.key
    }

    /// The short name of its key.
    #[must_use]
    pub fn key_name(&self) -> Option<&[u8]> {
        self.key_name.as_deref()
    }

    /// Whether it may sign others.
    #[must_use]
    pub const fn is_authority(&self) -> bool {
        self.is_authority
    }

    /// Whether `other` has the same name as whoever has signed this.
    #[must_use]
    pub fn is_from(&self, other: &Self) -> bool {
        self.issuer == other.subject
    }

    /// Whether `authority` has signed this.
    ///
    /// # Errors
    /// It has not, or may not.
    pub fn is_signed_by(&self, authority: &Self) -> Result<(), MatterError> {
        if !authority.is_authority || !self.is_from(authority) {
            return Err(MatterError::Crypto("somebody else has signed it".into()));
        }
        authority.key.verify(&self.signed, &self.signature)
    }

    /// The number of the maker, if there is one in the name.
    #[must_use]
    pub fn maker(&self) -> Option<u16> {
        self.number(1, "Mvid:")
    }

    /// The number of the product, if there is one in the name.
    #[must_use]
    pub fn product(&self) -> Option<u16> {
        self.number(2, "Mpid:")
    }

    /// The number with the attribute `kind`, or behind `mark` in the common
    /// name, where older certificates have it (6.2.2.2).
    fn number(&self, kind: u8, mark: &str) -> Option<u16> {
        let mut names = Reader(&self.subject).read().ok()?.inside();
        let mut common = None;
        while !names.is_done() {
            let mut pair = names.read().ok()?.inside().read().ok()?.inside();
            let object = pair.expect(der::OBJECT).ok()?.content;
            let text = std::str::from_utf8(pair.read().ok()?.content).ok()?;
            if object.strip_prefix(&MATTER[..]) == Some(&[kind]) {
                return four_digits(text);
            }
            if object == COMMON_NAME {
                common = text.split_once(mark).map(|(_, behind)| behind);
            }
        }
        four_digits(common?.get(..4)?)
    }
}

/// A number in four hexadecimal digits, in capital letters.
fn four_digits(text: &str) -> Option<u16> {
    let is_digit = |c: char| c.is_ascii_digit() || ('A'..='F').contains(&c);
    (text.len() == 4 && text.chars().all(is_digit))
        .then(|| u16::from_str_radix(text, 16).ok())
        .flatten()
}
