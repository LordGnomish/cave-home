// SPDX-License-Identifier: Apache-2.0
//! Exact numeric conversions for the JSON number model.
//!
//! [`crate::json::Value`] keeps every number as an `f64`, while the fields the
//! decision core reads from it are integers (`generation`, a webhook's
//! `status.code`). Each helper here returns, for **every** input, exactly what
//! the corresponding `as` cast returns. They are spelled out with integer
//! arithmetic on the bit patterns so the rounding, truncation and saturation
//! rules are explicit instead of implied by a cast.

/// 2^32 as an `f64`.
const TWO_POW_32: f64 = 4_294_967_296.0;

/// Number of explicit mantissa bits in an `f64`.
const MANTISSA_BITS: u64 = 52;

/// Exponent bias of an `f64`.
const EXPONENT_BIAS: u64 = 1023;

/// Biased exponent shared by the infinities and every `NaN`.
const EXPONENT_SPECIAL: u64 = 0x7ff;

/// `n as f64`: the nearest `f64`, ties to even.
///
/// Both 32-bit halves convert exactly and `high` (a 32-bit integer times a
/// power of two) is exact too, so the only rounding is the single
/// round-to-nearest-even of the final sum — the same rounding the cast does.
fn u64_to_f64(n: u64) -> f64 {
    let [b0, b1, b2, b3, b4, b5, b6, b7] = n.to_be_bytes();
    let high = f64::from(u32::from_be_bytes([b0, b1, b2, b3])) * TWO_POW_32;
    high + f64::from(u32::from_be_bytes([b4, b5, b6, b7]))
}

/// `n as f64`: the nearest `f64`, ties to even (exact up to ±2^53).
pub fn i64_to_f64(n: i64) -> f64 {
    let magnitude = u64_to_f64(n.unsigned_abs());
    if n < 0 { -magnitude } else { magnitude }
}

/// The magnitude of `x` with its fractional part cut off, saturating at
/// `u64::MAX` (which an infinity reaches as well). A `NaN` gives `0`.
const fn magnitude_to_u64(x: f64) -> u64 {
    let bits = x.to_bits();
    let exponent = (bits >> MANTISSA_BITS) & EXPONENT_SPECIAL;
    let fraction = bits & ((1 << MANTISSA_BITS) - 1);
    if exponent == EXPONENT_SPECIAL {
        return if fraction == 0 { u64::MAX } else { 0 };
    }
    if exponent < EXPONENT_BIAS {
        // |x| < 1, zero and the subnormals included.
        return 0;
    }
    let power = exponent - EXPONENT_BIAS;
    if power >= 64 {
        return u64::MAX;
    }
    // 1.fraction × 2^power, as an integer with the fractional bits cut off.
    let mantissa = fraction | (1 << MANTISSA_BITS);
    if power >= MANTISSA_BITS {
        mantissa << (power - MANTISSA_BITS)
    } else {
        mantissa >> (MANTISSA_BITS - power)
    }
}

/// `x as i64`: truncates toward zero, saturates at `i64::MIN` and
/// `i64::MAX`, and maps `NaN` to `0`.
pub fn f64_to_i64(x: f64) -> i64 {
    let magnitude = magnitude_to_u64(x);
    if x.is_sign_negative() {
        0_i64.checked_sub_unsigned(magnitude).unwrap_or(i64::MIN)
    } else {
        i64::try_from(magnitude).unwrap_or(i64::MAX)
    }
}

/// `x as u16`: truncates toward zero, saturates at `0` and `u16::MAX`, and
/// maps `NaN` to `0`.
pub fn f64_to_u16(x: f64) -> u16 {
    if x.is_sign_negative() {
        // Negative values (and a `NaN` with the sign bit set) go to 0.
        return 0;
    }
    u16::try_from(magnitude_to_u64(x)).unwrap_or(u16::MAX)
}

/// `n as u8`: the low eight bits of `n`.
pub const fn low_u8(n: u32) -> u8 {
    let [low, ..] = n.to_le_bytes();
    low
}

#[cfg(test)]
mod tests {
    use super::*;

    const TWO_POW_53: u64 = 1 << 53;

    const fn bits(x: f64) -> u64 {
        x.to_bits()
    }

    #[test]
    fn unsigned_to_float_is_exact_up_to_two_pow_53() {
        assert_eq!(bits(u64_to_f64(0)), bits(0.0));
        assert_eq!(bits(u64_to_f64(1)), bits(1.0));
        assert_eq!(bits(u64_to_f64(4_294_967_295)), bits(4_294_967_295.0));
        assert_eq!(bits(u64_to_f64(4_294_967_296)), bits(4_294_967_296.0));
        assert_eq!(
            bits(u64_to_f64(TWO_POW_53 - 1)),
            bits(9_007_199_254_740_991.0)
        );
        assert_eq!(bits(u64_to_f64(TWO_POW_53)), bits(9_007_199_254_740_992.0));
    }

    #[test]
    fn unsigned_to_float_rounds_ties_to_even_like_the_cast() {
        // 2^53 + 1 is halfway between two floats: the even one is below.
        assert_eq!(
            bits(u64_to_f64(TWO_POW_53 + 1)),
            bits(9_007_199_254_740_992.0)
        );
        assert_eq!(
            bits(u64_to_f64(TWO_POW_53 + 2)),
            bits(9_007_199_254_740_994.0)
        );
        // 2^53 + 3 is halfway again: the even one is above.
        assert_eq!(
            bits(u64_to_f64(TWO_POW_53 + 3)),
            bits(9_007_199_254_740_996.0)
        );
        // Rounding that carries from the low half into the high half.
        assert_eq!(
            bits(u64_to_f64(0x7fff_ffff_ffff_ffff)),
            bits(9_223_372_036_854_775_808.0)
        );
        // u64::MAX rounds up to 2^64.
        assert_eq!(
            bits(u64_to_f64(u64::MAX)),
            bits(18_446_744_073_709_551_616.0)
        );
    }

    #[test]
    fn signed_to_float_is_symmetric() {
        assert_eq!(bits(i64_to_f64(0)), bits(0.0));
        assert_eq!(bits(i64_to_f64(1)), bits(1.0));
        assert_eq!(bits(i64_to_f64(-1)), bits(-1.0));
        assert_eq!(bits(i64_to_f64(404)), bits(404.0));
        assert_eq!(
            bits(i64_to_f64(9_007_199_254_740_993)),
            bits(9_007_199_254_740_992.0)
        );
        assert_eq!(
            bits(i64_to_f64(-9_007_199_254_740_993)),
            bits(-9_007_199_254_740_992.0)
        );
        assert_eq!(
            bits(i64_to_f64(-9_007_199_254_740_995)),
            bits(-9_007_199_254_740_996.0)
        );
        assert_eq!(
            bits(i64_to_f64(i64::MAX)),
            bits(9_223_372_036_854_775_808.0)
        );
        assert_eq!(
            bits(i64_to_f64(i64::MIN)),
            bits(-9_223_372_036_854_775_808.0)
        );
    }

    #[test]
    fn magnitude_cuts_the_fraction_and_saturates() {
        assert_eq!(magnitude_to_u64(0.0), 0);
        assert_eq!(magnitude_to_u64(-0.0), 0);
        assert_eq!(magnitude_to_u64(f64::MIN_POSITIVE / 2.0), 0);
        assert_eq!(magnitude_to_u64(0.999_999), 0);
        assert_eq!(magnitude_to_u64(1.0), 1);
        assert_eq!(magnitude_to_u64(-2.9), 2);
        assert_eq!(magnitude_to_u64(4_294_967_296.75), 4_294_967_296);
        assert_eq!(magnitude_to_u64(9_007_199_254_740_992.0), TWO_POW_53);
        assert_eq!(magnitude_to_u64(9_223_372_036_854_775_808.0), 1 << 63);
        // The largest float below 2^64, then 2^64 itself.
        assert_eq!(
            magnitude_to_u64(18_446_744_073_709_549_568.0),
            0xffff_ffff_ffff_f800
        );
        assert_eq!(magnitude_to_u64(18_446_744_073_709_551_616.0), u64::MAX);
        assert_eq!(magnitude_to_u64(-1e300), u64::MAX);
        assert_eq!(magnitude_to_u64(f64::INFINITY), u64::MAX);
        assert_eq!(magnitude_to_u64(f64::NEG_INFINITY), u64::MAX);
        assert_eq!(magnitude_to_u64(f64::NAN), 0);
        assert_eq!(magnitude_to_u64(-f64::NAN), 0);
    }

    #[test]
    fn float_to_signed_truncates_and_saturates() {
        assert_eq!(f64_to_i64(0.0), 0);
        assert_eq!(f64_to_i64(-0.0), 0);
        assert_eq!(f64_to_i64(0.999_999), 0);
        assert_eq!(f64_to_i64(-0.999_999), 0);
        assert_eq!(f64_to_i64(2.9), 2);
        assert_eq!(f64_to_i64(-2.9), -2);
        assert_eq!(f64_to_i64(42.0), 42);
        assert_eq!(f64_to_i64(-42.0), -42);
        assert_eq!(f64_to_i64(8_999_999_999_999_999.0), 8_999_999_999_999_999);
        assert_eq!(f64_to_i64(-8_999_999_999_999_999.0), -8_999_999_999_999_999);
        assert_eq!(f64_to_i64(f64::NAN), 0);
        assert_eq!(f64_to_i64(-f64::NAN), 0);
        // The largest magnitudes that still fit.
        assert_eq!(
            f64_to_i64(9_223_372_036_854_774_784.0),
            9_223_372_036_854_774_784
        );
        assert_eq!(
            f64_to_i64(-9_223_372_036_854_774_784.0),
            -9_223_372_036_854_774_784
        );
        assert_eq!(f64_to_i64(-9_223_372_036_854_775_808.0), i64::MIN);
        // Everything beyond saturates.
        assert_eq!(f64_to_i64(9_223_372_036_854_775_808.0), i64::MAX);
        assert_eq!(f64_to_i64(-9_223_372_036_854_777_856.0), i64::MIN);
        assert_eq!(f64_to_i64(1e300), i64::MAX);
        assert_eq!(f64_to_i64(-1e300), i64::MIN);
        assert_eq!(f64_to_i64(f64::INFINITY), i64::MAX);
        assert_eq!(f64_to_i64(f64::NEG_INFINITY), i64::MIN);
    }

    #[test]
    fn float_to_u16_truncates_and_saturates() {
        assert_eq!(f64_to_u16(0.0), 0);
        assert_eq!(f64_to_u16(-0.0), 0);
        assert_eq!(f64_to_u16(0.99), 0);
        assert_eq!(f64_to_u16(1.0), 1);
        assert_eq!(f64_to_u16(403.0), 403);
        assert_eq!(f64_to_u16(403.9), 403);
        assert_eq!(f64_to_u16(65_534.999), 65_534);
        assert_eq!(f64_to_u16(65_535.0), u16::MAX);
        assert_eq!(f64_to_u16(65_535.9), u16::MAX);
        assert_eq!(f64_to_u16(65_536.0), u16::MAX);
        assert_eq!(f64_to_u16(70_000.0), u16::MAX);
        assert_eq!(f64_to_u16(1e300), u16::MAX);
        assert_eq!(f64_to_u16(f64::INFINITY), u16::MAX);
        assert_eq!(f64_to_u16(-0.5), 0);
        assert_eq!(f64_to_u16(-1.0), 0);
        assert_eq!(f64_to_u16(-70_000.0), 0);
        assert_eq!(f64_to_u16(f64::NEG_INFINITY), 0);
        assert_eq!(f64_to_u16(f64::NAN), 0);
        assert_eq!(f64_to_u16(-f64::NAN), 0);
    }

    #[test]
    fn low_u8_keeps_the_low_eight_bits() {
        assert_eq!(low_u8(0), 0);
        assert_eq!(low_u8(0x7f), 0x7f);
        assert_eq!(low_u8(0xff), 0xff);
        assert_eq!(low_u8(0x100), 0);
        assert_eq!(low_u8(0x1234_56ab), 0xab);
        assert_eq!(low_u8(u32::MAX), 0xff);
    }
}
