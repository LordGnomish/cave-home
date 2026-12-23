// SPDX-License-Identifier: Apache-2.0
//! Bits and bytes in a row. A reader returns `None` where the content ends or
//! makes no sense.

/// Writes bits, the first one as the highest of the first byte.
#[derive(Debug, Default)]
pub struct BitWriter {
    bytes: Vec<u8>,
    /// Bits that do not fill a byte yet, right-aligned.
    rest: u8,
    /// How many of them.
    used: u8,
}

impl BitWriter {
    /// The lowest `width` bits of `value`, 64 at most.
    pub fn push(&mut self, value: u64, width: u8) {
        for bit in (0..width.min(64)).rev() {
            self.rest = (self.rest << 1) | u8::from((value >> bit) & 1 == 1);
            self.used += 1;
            if self.used == 8 {
                self.bytes.push(self.rest);
                (self.rest, self.used) = (0, 0);
            }
        }
    }

    pub fn finish(mut self) -> Vec<u8> {
        if self.used > 0 {
            self.bytes.push(self.rest << (8 - self.used));
        }
        self.bytes
    }
}

#[derive(Debug)]
pub struct BitReader<'a> {
    bytes: &'a [u8],
    /// The next bit.
    at: usize,
}

impl<'a> BitReader<'a> {
    pub const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, at: 0 }
    }

    pub fn take(&mut self, width: u8) -> Option<u64> {
        let (mut value, mut missing) = (0_u64, usize::from(width));
        if missing > 64 || self.at + missing > self.bytes.len() * 8 {
            return None;
        }
        while missing > 0 {
            let byte = *self.bytes.get(self.at / 8)?;
            let left = 8 - self.at % 8;
            let now = left.min(missing);
            let bits = (byte >> (left - now)) & (0xFF >> (8 - now));
            value = (value << (now % 64)) | u64::from(bits);
            self.at += now;
            missing -= now;
        }
        Some(value)
    }

    pub fn flag(&mut self) -> Option<bool> {
        self.take(1).map(|bit| bit == 1)
    }
}

/// A number that is less than zero as one that is not: 0, -1, 1, -2, …
pub const fn zigzag(value: i64) -> u64 {
    u64::from_ne_bytes(((value << 1) ^ (value >> 63)).to_ne_bytes())
}

pub const fn unzigzag(value: u64) -> i64 {
    let half = i64::from_ne_bytes((value >> 1).to_ne_bytes());
    if value & 1 == 0 { half } else { !half }
}

/// Writes whole bytes: small numbers in few of them, texts with their length.
#[derive(Debug, Default)]
pub struct ByteWriter(pub Vec<u8>);

impl ByteWriter {
    pub fn unsigned(&mut self, mut value: u64) {
        while value > 0x7F {
            self.0.push(value.to_le_bytes()[0] | 0x80);
            value >>= 7;
        }
        self.0.push(value.to_le_bytes()[0]);
    }

    pub fn signed(&mut self, value: i64) {
        self.unsigned(zigzag(value));
    }

    pub fn size(&mut self, value: usize) {
        self.unsigned(value as u64);
    }

    pub fn text(&mut self, text: &str) {
        self.size(text.len());
        self.0.extend_from_slice(text.as_bytes());
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ByteReader<'a>(pub &'a [u8]);

impl<'a> ByteReader<'a> {
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub fn bytes(&mut self, len: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(taken)
    }

    pub fn byte(&mut self) -> Option<u8> {
        self.bytes(1)?.first().copied()
    }

    /// `N` bytes, for a number of a fixed width.
    pub fn array<const N: usize>(&mut self) -> Option<[u8; N]> {
        self.bytes(N)?.try_into().ok()
    }

    pub fn unsigned(&mut self) -> Option<u64> {
        let mut value = 0_u64;
        for shift in (0..64).step_by(7) {
            let byte = self.byte()?;
            value |= u64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    pub fn signed(&mut self) -> Option<i64> {
        self.unsigned().map(unzigzag)
    }

    pub fn size(&mut self) -> Option<usize> {
        usize::try_from(self.unsigned()?).ok()
    }

    /// How many things follow. Each takes a byte at least, so there cannot be
    /// more of them than bytes.
    pub fn count(&mut self) -> Option<usize> {
        self.size().filter(|count| *count <= self.0.len())
    }

    pub fn text(&mut self) -> Option<&'a str> {
        let len = self.size()?;
        std::str::from_utf8(self.bytes(len)?).ok()
    }
}
