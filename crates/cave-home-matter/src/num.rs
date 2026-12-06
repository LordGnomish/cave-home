// SPDX-License-Identifier: Apache-2.0
//! Exact narrowing conversions for the setup payload's bit fields.
//!
//! The QR payload is read field by field into a `u32` and each field is then
//! stored in the narrower integer the payload model uses. Each helper here
//! returns, for **every** input, exactly what the `as` cast it replaces
//! returns: the low bits of the value. They are spelled out on the
//! little-endian bytes so the truncation is explicit instead of implied by a
//! cast.

/// `n as u8`: the low eight bits of `n`.
pub const fn low_u8(n: u32) -> u8 {
    let [low, ..] = n.to_le_bytes();
    low
}

/// `n as u16`: the low sixteen bits of `n`.
pub const fn low_u16(n: u32) -> u16 {
    let [b0, b1, ..] = n.to_le_bytes();
    u16::from_le_bytes([b0, b1])
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Values around every byte boundary, with and without high bits set.
    fn samples() -> Vec<u32> {
        let mut out = Vec::new();
        for shift in 0..32 {
            let bit = 1u32 << shift;
            out.extend([bit - 1, bit, bit | 1, !bit, bit.wrapping_mul(0x0101_0101)]);
        }
        out.extend([0, 0x7f, 0x80, 0xff, 0x100, 0x7fff, 0x8000, 0xffff, 0x1_0000]);
        out.extend([0x1234_56ab, 0xfedc_ba98, u32::MAX]);
        out.extend(0..=0x0001_02ff);
        out
    }

    #[test]
    fn low_u8_keeps_the_low_eight_bits() {
        assert_eq!(low_u8(0), 0);
        assert_eq!(low_u8(0x7f), 0x7f);
        assert_eq!(low_u8(0x80), 0x80);
        assert_eq!(low_u8(0xff), 0xff);
        assert_eq!(low_u8(0x100), 0);
        assert_eq!(low_u8(0x1234_56ab), 0xab);
        assert_eq!(low_u8(u32::MAX), 0xff);
    }

    #[test]
    fn low_u16_keeps_the_low_sixteen_bits() {
        assert_eq!(low_u16(0), 0);
        assert_eq!(low_u16(0xff), 0xff);
        assert_eq!(low_u16(0x100), 0x100);
        assert_eq!(low_u16(0x7fff), 0x7fff);
        assert_eq!(low_u16(0x8000), 0x8000);
        assert_eq!(low_u16(0xffff), 0xffff);
        assert_eq!(low_u16(0x1_0000), 0);
        assert_eq!(low_u16(0x1234_56ab), 0x56ab);
        assert_eq!(low_u16(u32::MAX), 0xffff);
    }

    /// Masking to the target width and then converting without loss is the
    /// definition of the truncating cast.
    #[test]
    fn helpers_equal_mask_then_lossless_conversion() {
        for n in samples() {
            assert_eq!(Ok(low_u8(n)), u8::try_from(n & 0xff), "{n:#x}");
            assert_eq!(Ok(low_u16(n)), u16::try_from(n & 0xffff), "{n:#x}");
        }
    }
}
