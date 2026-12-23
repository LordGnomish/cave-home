// SPDX-License-Identifier: Apache-2.0
//! The little of DER (ITU-T X.690) that certificates need: to write one, and to
//! read one that somebody else has made.

use crate::error::MatterError;

pub const BOOLEAN: u8 = 0x01;
pub const INTEGER: u8 = 0x02;
pub const BITS: u8 = 0x03;
pub const BYTES: u8 = 0x04;
pub const OBJECT: u8 = 0x06;
pub const UTF8: u8 = 0x0C;
pub const PRINTABLE: u8 = 0x13;
pub const UTC_TIME: u8 = 0x17;
pub const LONG_TIME: u8 = 0x18;
pub const SEQUENCE: u8 = 0x30;
pub const SET: u8 = 0x31;

/// ECDSA with SHA-256, as an algorithm.
pub const ECDSA_SHA256: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x04, 0x03, 0x02];
/// A key on a curve, and the curve P-256.
const EC_KEY: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x02, 0x01];
const P256: &[u8] = &[0x2A, 0x86, 0x48, 0xCE, 0x3D, 0x03, 0x01, 0x07];

fn wrong() -> MatterError {
    MatterError::Crypto("this is not a certificate".into())
}

/// One thing, with everything that is in it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Item<'a> {
    pub tag: u8,
    pub content: &'a [u8],
    /// The bytes of all of it.
    pub whole: &'a [u8],
}

/// What has not been read yet.
#[derive(Debug, Clone, Copy)]
pub struct Reader<'a>(pub &'a [u8]);

impl<'a> Reader<'a> {
    #[must_use]
    pub const fn is_done(&self) -> bool {
        self.0.is_empty()
    }

    /// The next thing.
    ///
    /// # Errors
    /// There is none.
    pub fn read(&mut self) -> Result<Item<'a>, MatterError> {
        let all = self.0;
        let [tag, first, rest @ ..] = all else {
            return Err(wrong());
        };
        let (length, rest) = match first {
            0..=0x7F => (usize::from(*first), rest),
            // Two bytes are enough for 65535, and no certificate is longer.
            0x81 | 0x82 => {
                let (bytes, rest) = rest
                    .split_at_checked(usize::from(first & 0x7F))
                    .ok_or_else(wrong)?;
                let length = bytes
                    .iter()
                    .fold(0, |length, byte| length << 8 | usize::from(*byte));
                (length, rest)
            }
            _ => return Err(wrong()),
        };
        let (content, behind) = rest.split_at_checked(length).ok_or_else(wrong)?;
        self.0 = behind;
        Ok(Item {
            tag: *tag,
            content,
            whole: all.get(..all.len() - behind.len()).ok_or_else(wrong)?,
        })
    }

    /// The next thing, which is to be a `tag`.
    ///
    /// # Errors
    /// It is something else.
    pub fn expect(&mut self, tag: u8) -> Result<Item<'a>, MatterError> {
        let item = self.read()?;
        (item.tag == tag).then_some(item).ok_or_else(wrong)
    }

    /// The next thing, if it is a `tag`.
    ///
    /// # Errors
    /// It is one and is not complete.
    pub fn take_if(&mut self, tag: u8) -> Result<Option<Item<'a>>, MatterError> {
        if self.0.first() == Some(&tag) {
            self.read().map(Some)
        } else {
            Ok(None)
        }
    }
}

impl<'a> Item<'a> {
    /// What is in it.
    #[must_use]
    pub const fn inside(&self) -> Reader<'a> {
        Reader(self.content)
    }

    /// The bytes in a string of bits that has whole bytes.
    ///
    /// # Errors
    /// It is something else.
    pub fn bits(&self) -> Result<&'a [u8], MatterError> {
        match self.content {
            [0, bytes @ ..] if self.tag == BITS => Ok(bytes),
            _ => Err(wrong()),
        }
    }
}

/// A thing of the kind `tag` with `parts` in it.
#[must_use]
pub fn item(tag: u8, parts: &[&[u8]]) -> Vec<u8> {
    let length: usize = parts.iter().map(|part| part.len()).sum();
    let mut bytes = vec![tag];
    let [.., b, c] = length.to_be_bytes();
    match length {
        0..=0x7F => bytes.push(c),
        0x80..=0xFF => bytes.extend([0x81, c]),
        _ => bytes.extend([0x82, b, c]),
    }
    for part in parts {
        bytes.extend(*part);
    }
    bytes
}

/// A positive number.
#[must_use]
pub fn integer(number: &[u8]) -> Vec<u8> {
    let zeros = number.iter().take_while(|byte| **byte == 0).count();
    let short = number.get(zeros..).unwrap_or_default();
    match short.first() {
        None => item(INTEGER, &[&[0]]),
        // The first bit would say that it is negative.
        Some(0x80..) => item(INTEGER, &[&[0], short]),
        Some(_) => item(INTEGER, &[short]),
    }
}

/// A string of bits that has whole bytes.
#[must_use]
pub fn bits(bytes: &[u8]) -> Vec<u8> {
    item(BITS, &[&[0], bytes])
}

/// The algorithm every signature here is made with.
#[must_use]
pub fn algorithm() -> Vec<u8> {
    item(SEQUENCE, &[&item(OBJECT, &[ECDSA_SHA256])])
}

/// A key on the curve P-256.
#[must_use]
pub fn public_key(key: &[u8]) -> Vec<u8> {
    let kind = item(
        SEQUENCE,
        &[&item(OBJECT, &[EC_KEY]), &item(OBJECT, &[P256])],
    );
    item(SEQUENCE, &[&kind, &bits(key)])
}

/// The bytes of the key that [`public_key`] writes.
///
/// # Errors
/// It is another kind of key.
pub fn read_public_key<'a>(item: &Item<'a>) -> Result<&'a [u8], MatterError> {
    let mut parts = item.inside();
    let mut kind = parts.expect(SEQUENCE)?.inside();
    let is_known = kind.expect(OBJECT)?.content == EC_KEY && kind.expect(OBJECT)?.content == P256;
    if !is_known {
        return Err(wrong());
    }
    parts.expect(BITS)?.bits()
}

/// A signature as certificates have it: two numbers.
#[must_use]
pub fn signature(signature: &[u8; 64]) -> Vec<u8> {
    let (r, s) = signature.split_at(32);
    item(SEQUENCE, &[&integer(r), &integer(s)])
}

/// The two numbers in `bytes`, each in 32 bytes.
///
/// # Errors
/// It is no signature.
pub fn read_signature(bytes: &[u8]) -> Result<[u8; 64], MatterError> {
    let mut parts = Reader(bytes).expect(SEQUENCE)?.inside();
    let mut signature = [0; 64];
    let (r, s) = signature.split_at_mut(32);
    for half in <[_; 2]>::from((r, s)) {
        let number = parts.expect(INTEGER)?.content;
        let number = number.strip_prefix(&[0]).unwrap_or(number);
        let start = half.len().checked_sub(number.len()).ok_or_else(wrong)?;
        half.get_mut(start..)
            .ok_or_else(wrong)?
            .copy_from_slice(number);
    }
    Ok(signature)
}
