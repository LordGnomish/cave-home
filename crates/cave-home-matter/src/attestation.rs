// SPDX-License-Identifier: Apache-2.0
//! Whether a device is what it says it is (Matter core specification, 6.2 and
//! 6.3), as far as that can be told without asking anybody on the internet.
//!
//! A device has a certificate from the factory, signed by its maker, who has
//! one signed by an authority that the alliance behind Matter lists. That list
//! is a service on the internet, so the hub has only the certificates that
//! somebody has put into a folder ([`Trusted::from_folder`]). Without the right
//! one a device can prove that it has the key to its certificate, and that all
//! it says fits together, but not that its maker is known. The home then takes
//! it and says so ([`Maker::Unknown`]).

use crate::crypto::Key;
use crate::der::{self, Reader};
use crate::error::MatterError;
use crate::tlv::Value;
use crate::x509::X509;
use std::fs;
use std::io;
use std::path::Path;
use thiserror::Error;

/// `1.2.840.113549.1.7.2`, a signed text (RFC 5652).
const SIGNED: &[u8] = &[0x2A, 0x86, 0x48, 0x86, 0xF7, 0x0D, 0x01, 0x07, 0x02];

/// The makers with these numbers are nobody: they are for tests (2.5.2.1).
const FOR_TESTS: std::ops::RangeInclusive<u16> = 0xFFF1..=0xFFF4;

/// The certificates that this hub believes without anybody vouching for them:
/// of authorities for makers, and of those who sign declarations.
#[derive(Debug, Clone, Default)]
pub struct Trusted(Vec<X509>);

impl Trusted {
    #[must_use]
    pub fn new(certificates: impl IntoIterator<Item = X509>) -> Self {
        Self(certificates.into_iter().collect())
    }

    /// Those in the files of `folder` that end in `.der` or `.pem`. A file that
    /// is no certificate is left out. A folder that is not there has none.
    ///
    /// # Errors
    /// The folder is there and cannot be read.
    pub fn from_folder(folder: &Path) -> io::Result<Self> {
        let files = match fs::read_dir(folder) {
            Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Self::default()),
            files => files?,
        };
        let mut certificates = Vec::new();
        for file in files {
            let path = file?.path();
            let ending = path.extension().and_then(|ending| ending.to_str());
            let bytes = match ending {
                Some("der") => fs::read(&path)?,
                Some("pem") => from_pem(&fs::read(&path)?).unwrap_or_default(),
                _ => continue,
            };
            certificates.extend(X509::from_der(&bytes));
        }
        Ok(Self(certificates))
    }

    /// Whether `certificate` is one of them.
    #[must_use]
    pub fn has(&self, certificate: &X509) -> bool {
        self.0.contains(certificate)
    }
}

/// The bytes of the first certificate in a text (RFC 7468).
fn from_pem(text: &[u8]) -> Option<Vec<u8>> {
    let text = std::str::from_utf8(text).ok()?;
    let (_, rest) = text.split_once("-----BEGIN CERTIFICATE-----")?;
    let (body, _) = rest.split_once("-----END CERTIFICATE-----")?;
    from_base64(body)
}

/// The bytes that `text` writes down with 64 letters (RFC 4648, 4).
fn from_base64(text: &str) -> Option<Vec<u8>> {
    let letters = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut bytes = Vec::new();
    let (mut bits, mut count) = (0_u32, 0);
    for letter in text.chars().filter(|c| !c.is_whitespace() && *c != '=') {
        let value = letters.find(letter)?;
        bits = bits << 6 | u32::try_from(value).ok()?;
        count += 6;
        if count >= 8 {
            count -= 8;
            bytes.push(u8::try_from(bits >> count & 0xFF).ok()?);
        }
    }
    Some(bytes)
}

/// Which products the alliance has certified, in a text that every device has
/// with it (6.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declaration {
    pub maker: u16,
    pub products: Vec<u16>,
    /// The maker and the product in the certificate of the device, if they are
    /// others than those of the product that is sold.
    pub device_from: Option<(u16, u16)>,
    kind: u8,
    text: Vec<u8>,
    signer: Vec<u8>,
    signature: [u8; 64],
}

impl Declaration {
    /// # Errors
    /// `bytes` is no declaration.
    pub fn from_der(bytes: &[u8]) -> Result<Self, MatterError> {
        let wrong = || MatterError::Crypto("this is no declaration".into());
        let mut outer = Reader(bytes).expect(der::SEQUENCE)?.inside();
        if outer.expect(der::OBJECT)?.content != SIGNED {
            return Err(wrong());
        }
        let mut parts = outer.expect(0xA0)?.inside().expect(der::SEQUENCE)?.inside();
        parts.expect(der::INTEGER)?;
        parts.expect(der::SET)?;
        let mut content = parts.expect(der::SEQUENCE)?.inside();
        content.expect(der::OBJECT)?;
        let text = content.expect(0xA0)?.inside().expect(der::BYTES)?.content;
        let mut signer = parts
            .expect(der::SET)?
            .inside()
            .expect(der::SEQUENCE)?
            .inside();
        signer.expect(der::INTEGER)?;
        let name = signer.expect(0x80)?.content;
        signer.expect(der::SEQUENCE)?;
        signer.expect(der::SEQUENCE)?;
        let signature = der::read_signature(signer.expect(der::BYTES)?.content)?;

        let value = Value::from_bytes(text).map_err(|_| wrong())?;
        let number = |name| value.get(name).and_then(Value::number::<u16>);
        let products = value.get(2).and_then(Value::items).ok_or_else(wrong)?;
        let products: Option<_> = products.iter().map(Value::number).collect();
        Ok(Self {
            maker: number(1).ok_or_else(wrong)?,
            products: products.ok_or_else(wrong)?,
            device_from: number(9).zip(number(10)),
            kind: value.get(8).and_then(Value::number).ok_or_else(wrong)?,
            text: text.to_vec(),
            signer: name.to_vec(),
            signature,
        })
    }

    /// Whether it is about this product.
    #[must_use]
    pub fn is_for(&self, maker: u16, product: u16) -> bool {
        self.maker == maker && self.products.contains(&product)
    }

    /// Whether it says that the product has not been certified yet.
    #[must_use]
    pub const fn is_only_a_test(&self) -> bool {
        self.kind == 0
    }

    /// Whether `signer` has signed it.
    ///
    /// # Errors
    /// It has not.
    pub fn is_signed_by(&self, signer: &X509) -> Result<(), MatterError> {
        if signer.key_name() != Some(&self.signer) {
            return Err(MatterError::Crypto("somebody else has signed it".into()));
        }
        signer.key().verify(&self.text, &self.signature)
    }
}

/// What a device has said when it was asked who it is.
#[derive(Debug, Clone)]
pub struct Proof {
    /// Its answer as it was signed.
    pub elements: Vec<u8>,
    pub signature: Vec<u8>,
    /// What only this session has.
    pub challenge: Key,
    /// What it was asked with.
    pub nonce: [u8; 32],
    /// The certificate of the device, and the one it is signed with.
    pub device: Vec<u8>,
    pub middle: Vec<u8>,
    /// What the device says elsewhere about its maker and product.
    pub maker: u16,
    pub product: u16,
}

/// Whether anybody here knows who has made the device.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Maker {
    /// An authority this hub believes has signed the maker's certificate.
    Known,
    /// Nobody here knows it.
    Unknown,
    /// Nobody here knows it, and the device says of itself that it is one for
    /// tests.
    Test,
}

/// Whether anybody here knows who has signed the declaration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhoSigned {
    Known,
    Nobody,
}

/// What can be said about a device that has not contradicted itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Findings {
    pub maker: Maker,
    pub declaration: WhoSigned,
}

/// A device is not what it says.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum NotGenuine {
    #[error("it could not show that its certificate is its own")]
    Signature,
    #[error("it has answered another question than the one it was asked")]
    OldAnswer,
    #[error("its certificates do not belong together")]
    Certificates,
    #[error("it says in one place that it is another product than in the other")]
    OtherProduct,
    #[error("the paper that says that it was tested is not its own")]
    Declaration,
}

impl Proof {
    /// Look at everything a device has said about itself.
    ///
    /// # Errors
    /// It contradicts itself.
    pub fn check(&self, trusted: &Trusted) -> Result<Findings, NotGenuine> {
        let device = X509::from_der(&self.device).map_err(|_| NotGenuine::Certificates)?;
        let middle = X509::from_der(&self.middle).map_err(|_| NotGenuine::Certificates)?;
        if device.is_authority() || device.is_signed_by(&middle).is_err() {
            return Err(NotGenuine::Certificates);
        }
        let signed = [&self.elements[..], &self.challenge].concat();
        device
            .key()
            .verify(&signed, &self.signature)
            .map_err(|_| NotGenuine::Signature)?;

        let elements = Value::from_bytes(&self.elements).map_err(|_| NotGenuine::Signature)?;
        if elements.get(2).and_then(Value::bytes) != Some(&self.nonce) {
            return Err(NotGenuine::OldAnswer);
        }
        let declaration = elements.get(1).and_then(Value::bytes).unwrap_or_default();
        let declaration =
            Declaration::from_der(declaration).map_err(|_| NotGenuine::Declaration)?;
        self.check_product(&device, &middle, &declaration)?;

        let is_known = trusted
            .0
            .iter()
            .any(|authority| middle.is_signed_by(authority).is_ok());
        let is_signed = trusted
            .0
            .iter()
            .any(|signer| declaration.is_signed_by(signer).is_ok());
        Ok(Findings {
            maker: match is_known {
                true => Maker::Known,
                false if FOR_TESTS.contains(&self.maker) => Maker::Test,
                false => Maker::Unknown,
            },
            declaration: if is_signed {
                WhoSigned::Known
            } else {
                WhoSigned::Nobody
            },
        })
    }

    /// The numbers of the maker and of the product are in four places, and are
    /// the same in all of them (6.2.3.1 and 6.3.2).
    fn check_product(
        &self,
        device: &X509,
        middle: &X509,
        declaration: &Declaration,
    ) -> Result<(), NotGenuine> {
        if !declaration.is_for(self.maker, self.product) {
            return Err(NotGenuine::OtherProduct);
        }
        let own = declaration
            .device_from
            .unwrap_or((self.maker, self.product));
        let is_own = (device.maker(), device.product()) == (Some(own.0), Some(own.1));
        let is_middle = middle.maker() == Some(own.0)
            && middle.product().is_none_or(|product| product == own.1);
        if is_own && is_middle {
            Ok(())
        } else {
            Err(NotGenuine::OtherProduct)
        }
    }
}
