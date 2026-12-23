// SPDX-License-Identifier: Apache-2.0
//! Bytes as text: two digits from 0 to f for each.

use std::fmt::Write;

/// `bytes` in small digits.
pub fn encode(bytes: &[u8]) -> String {
    let mut text = String::with_capacity(2 * bytes.len());
    for byte in bytes {
        // Writing to a string does not fail.
        let _ = write!(text, "{byte:02x}");
    }
    text
}

/// The bytes that `text` stands for, `None` if it is not what [`encode`] makes
/// of `N` bytes.
pub fn decode<const N: usize>(text: &[u8]) -> Option<[u8; N]> {
    if text.len() != 2 * N {
        return None;
    }
    let mut bytes = [0; N];
    for (byte, digits) in bytes.iter_mut().zip(text.chunks_exact(2)) {
        *byte = (digit(digits[0])? << 4) | digit(digits[1])?;
    }
    Some(bytes)
}

const fn digit(digit: u8) -> Option<u8> {
    match digit {
        b'0'..=b'9' => Some(digit - b'0'),
        b'a'..=b'f' => Some(digit - b'a' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::{decode, encode};

    #[test]
    fn bytes_come_back_from_their_text() {
        let bytes: [u8; 256] = std::array::from_fn(|at| u8::try_from(at).unwrap_or_default());
        let text = encode(&bytes);
        assert!(text.starts_with("000102"), "{text}");
        assert!(text.ends_with("fdfeff"), "{text}");
        assert_eq!(decode(text.as_bytes()), Some(bytes));
    }

    #[test]
    fn there_is_one_text_for_bytes_and_no_other() {
        assert_eq!(decode(b"0aff"), Some([0x0a, 0xff]));
        for text in ["", "0aff0", "0af", "0aff00", "0AFF", "0a f", "+aff", "0xff"] {
            assert_eq!(decode::<2>(text.as_bytes()), None, "{text}");
        }
        assert_eq!(decode::<1>("ü".as_bytes()), None);
    }
}
