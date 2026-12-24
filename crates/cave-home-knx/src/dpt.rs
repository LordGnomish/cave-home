// SPDX-License-Identifier: Apache-2.0
// Copyright 2026 cave-home contributors
//! KNX Datapoint Types (DPTs) — the codec that turns raw bus bytes into
//! semantic values and back.
//!
//! Every codec here is **pure byte logic**, implemented from the public KNX
//! datapoint-type tables (the encodings xknx — MIT — also implements; behavior
//! referenced, code first-party). Each function is total: it returns
//! [`Result`] and never panics, rejecting out-of-range values and wrong payload
//! lengths.
//!
//! DPTs covered (the residential core):
//!
//! | Main | Width   | Meaning                                            |
//! |------|---------|----------------------------------------------------|
//! | 1.x  | 1 bit   | boolean — switch / up-down / open-close            |
//! | 2.x  | 2 bit   | 1-bit value with a priority/control flag           |
//! | 3.x  | 4 bit   | dimming / blind control — direction + step code    |
//! | 4.x  | 1 byte  | one character (ASCII / latin-1)                    |
//! | 5.x  | 1 byte  | unsigned — scaling 0..=100 %, angle 0..=360°, raw  |
//! | 6.x  | 1 byte  | signed (two's complement)                          |
//! | 7.x  | 2 byte  | unsigned 16-bit                                     |
//! | 8.x  | 2 byte  | signed 16-bit                                      |
//! | 9.x  | 2 byte  | the KNX 16-bit float (sign, 4-bit exp, 11-bit mant)|
//! | 12.x | 4 byte  | unsigned 32-bit                                     |
//! | 13.x | 4 byte  | signed 32-bit                                      |
//! | 14.x | 4 byte  | IEEE-754 single-precision float                    |
//! | 16.x | 14 byte | string (latin-1 / ASCII), null-padded              |
//! | 17.x | 1 byte  | number of a scene                                  |
//! | 18.x | 1 byte  | call or learn a scene                              |
//! | 20.x | 1 byte  | modes of heating and cooling                       |
//! | 29.x | 8 byte  | signed 64-bit                                      |
//! | 232.x| 3 byte  | red, green and blue                                |
//! | 234.x| 2 byte  | two letters for a language or a region             |
//! | 242.x| 6 byte  | point of the CIE 1931 color space and brightness   |
//! | 251.x| 6 byte  | red, green, blue and white                         |

use crate::error::{KnxError, Result};

/// Helper: build a conversion error.
fn conv(msg: impl Into<String>) -> KnxError {
    KnxError::Conversion(msg.into())
}

/// Require an exact payload length, or fail.
fn expect_len(bytes: &[u8], want: usize, what: &str) -> Result<()> {
    if bytes.len() != want {
        return Err(conv(format!(
            "{what}: expected {want} byte(s), got {}",
            bytes.len()
        )));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// DPT 1.x — 1-bit boolean.
// ---------------------------------------------------------------------------

/// DPT 1.x — a single boolean bit (bit 0). Sub-types (1.001 switch, 1.008
/// up/down, 1.009 open/close, …) share this encoding; the meaning of `true`
/// is given by the sub-type, which the codec is agnostic to.
pub mod dpt1 {
    use super::{Result, conv};

    /// Encode a boolean to its 1-bit value (`0` or `1`), the small payload that
    /// rides inside the telegram's application byte.
    #[must_use]
    pub const fn encode(value: bool) -> u8 {
        value as u8
    }

    /// Decode the 1-bit value back to a boolean. Only bit 0 is significant;
    /// any other set bit is rejected as malformed.
    ///
    /// # Errors
    /// Returns a conversion error if bits above bit 0 are set.
    pub fn decode(byte: u8) -> Result<bool> {
        match byte {
            0 => Ok(false),
            1 => Ok(true),
            other => Err(conv(format!("boolean must be 0 or 1, got {other}"))),
        }
    }
}

// ---------------------------------------------------------------------------
// DPT 2.x — 1-bit value with a control flag.
// ---------------------------------------------------------------------------

/// DPT 2.x — a 1-bit value plus a 1-bit "control" flag, packed into 2 bits:
/// `bit1 = control`, `bit0 = value`. When `control` is `false` the value is a
/// non-binding suggestion; when `true` it is a priority command.
pub mod dpt2 {
    use super::{Result, conv};

    /// A controlled boolean: the underlying on/off plus whether it is a
    /// priority ("control") command.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Controlled {
        /// `true` = priority/forced; `false` = advisory.
        pub control: bool,
        /// The boolean value itself.
        pub value: bool,
    }

    /// Encode into the 2-bit field.
    #[must_use]
    pub const fn encode(c: Controlled) -> u8 {
        ((c.control as u8) << 1) | (c.value as u8)
    }

    /// Decode from the 2-bit field. Bits above bit 1 must be clear.
    ///
    /// # Errors
    /// Returns a conversion error if bits above bit 1 are set.
    pub fn decode(byte: u8) -> Result<Controlled> {
        if byte > 0b11 {
            return Err(conv(format!("controlled bit uses only 2 bits, got {byte}")));
        }
        Ok(Controlled {
            control: (byte & 0b10) != 0,
            value: (byte & 0b01) != 0,
        })
    }
}

// ---------------------------------------------------------------------------
// DPT 3.x — 4-bit dimming / blind control.
// ---------------------------------------------------------------------------

/// DPT 3.x — 4-bit relative control for dimming (3.007) and blinds (3.008):
/// `bit3 = direction` (1 = up/brighter, 0 = down/darker), `bits2..0 = step
/// code` (0 = break/stop, 1..=7 = step intervals).
pub mod dpt3 {
    use super::{Result, conv};

    /// Travel direction of a relative control step.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Direction {
        /// Brighter, or blind up.
        Up,
        /// Darker, or blind down.
        Down,
    }

    /// A 3-bit step control: a direction plus a step code. Step code `0` is the
    /// "break"/stop command (direction is then irrelevant).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Control {
        /// Direction of travel.
        pub direction: Direction,
        /// Step code: `0` stops, `1..=7` are progressively smaller intervals.
        pub step_code: u8,
    }

    impl Control {
        /// `true` when this is the stop ("break") command.
        #[must_use]
        pub const fn is_stop(self) -> bool {
            self.step_code == 0
        }
    }

    /// Encode into the 4-bit field.
    ///
    /// # Errors
    /// Returns a conversion error if `step_code > 7`.
    pub fn encode(c: Control) -> Result<u8> {
        if c.step_code > 7 {
            return Err(conv(format!(
                "step code uses 3 bits (0..=7), got {}",
                c.step_code
            )));
        }
        let dir_bit = match c.direction {
            Direction::Up => 1u8,
            Direction::Down => 0u8,
        };
        Ok((dir_bit << 3) | c.step_code)
    }

    /// Decode from the 4-bit field. Bits above bit 3 must be clear.
    ///
    /// # Errors
    /// Returns a conversion error if bits above bit 3 are set.
    pub fn decode(byte: u8) -> Result<Control> {
        if byte > 0b1111 {
            return Err(conv(format!("control uses 4 bits, got {byte}")));
        }
        Ok(Control {
            direction: if byte & 0b1000 != 0 {
                Direction::Up
            } else {
                Direction::Down
            },
            step_code: byte & 0b0111,
        })
    }
}

// ---------------------------------------------------------------------------
// DPT 4.x — one character.
// ---------------------------------------------------------------------------

/// DPT 4.x — one character, in ASCII (4.001) or Latin-1 (4.002).
pub mod dpt4 {
    use super::{Result, expect_len};

    /// `None` for the byte that is zero: it stands for no character. ASCII is a
    /// part of Latin-1.
    ///
    /// # Errors
    /// There is not one byte.
    pub fn decode(bytes: &[u8]) -> Result<Option<char>> {
        expect_len(bytes, 1, "DPT 4")?;
        Ok(Some(char::from(bytes[0])).filter(|character| *character != '\0'))
    }
}

// ---------------------------------------------------------------------------
// DPT 5.x — 1-byte unsigned.
// ---------------------------------------------------------------------------

/// DPT 5.x — 1-byte unsigned values with three common readings:
/// scaling (5.001, `0..=100 %`), angle (5.003, `0..=360°`), and raw counter
/// (5.010, `0..=255`). Scaling/angle map a real range linearly across `0..=255`
/// with round-half-up rounding (matching ETS / xknx).
pub mod dpt5 {
    use super::{Result, conv};

    /// DPT 5.001 — encode a percentage `0.0..=100.0` to a byte.
    ///
    /// `round(value / 100 * 255)`. So `50 %` → `128` (`127.5` rounds up).
    ///
    /// # Errors
    /// Returns a conversion error if `value` is outside `0.0..=100.0` or NaN.
    pub fn encode_scaling(value: f64) -> Result<u8> {
        encode_ranged(value, 100.0, "percentage")
    }

    /// DPT 5.001 — decode a byte back to a `0.0..=100.0` percentage.
    #[must_use]
    pub fn decode_scaling(byte: u8) -> f64 {
        decode_ranged(byte, 100.0)
    }

    /// DPT 5.003 — encode an angle `0.0..=360.0` to a byte.
    ///
    /// # Errors
    /// Returns a conversion error if `value` is outside `0.0..=360.0` or NaN.
    pub fn encode_angle(value: f64) -> Result<u8> {
        encode_ranged(value, 360.0, "angle")
    }

    /// DPT 5.003 — decode a byte back to a `0.0..=360.0` angle.
    #[must_use]
    pub fn decode_angle(byte: u8) -> f64 {
        decode_ranged(byte, 360.0)
    }

    /// DPT 5.010 — the raw byte counter, identity.
    #[must_use]
    pub const fn encode_raw(value: u8) -> u8 {
        value
    }

    /// DPT 5.010 — decode the raw byte counter, identity.
    #[must_use]
    pub const fn decode_raw(byte: u8) -> u8 {
        byte
    }

    fn encode_ranged(value: f64, top: f64, what: &str) -> Result<u8> {
        if value.is_nan() || !(0.0..=top).contains(&value) {
            return Err(conv(format!("{what} {value} out of range (0..={top})")));
        }
        Ok((value / top * 255.0).round() as u8)
    }

    fn decode_ranged(byte: u8, top: f64) -> f64 {
        f64::from(byte) / 255.0 * top
    }
}

// ---------------------------------------------------------------------------
// DPT 6.x — 1-byte signed.
// ---------------------------------------------------------------------------

/// DPT 6.x — 1-byte signed integer (two's complement, `-128..=127`).
pub mod dpt6 {
    use super::{Result, expect_len};

    /// Encode a signed 8-bit value.
    #[must_use]
    pub const fn encode(value: i8) -> [u8; 1] {
        [value as u8]
    }

    /// Decode a 1-byte payload to a signed 8-bit value.
    ///
    /// # Errors
    /// Returns a conversion error if the payload is not exactly 1 byte.
    pub fn decode(bytes: &[u8]) -> Result<i8> {
        expect_len(bytes, 1, "8-bit signed")?;
        Ok(bytes[0] as i8)
    }
}

// ---------------------------------------------------------------------------
// DPT 7.x / 8.x — 2-byte integers.
// ---------------------------------------------------------------------------

/// DPT 7.x — 2-byte unsigned integer, big-endian (`0..=65535`).
pub mod dpt7 {
    use super::{Result, expect_len};

    /// Encode a `u16` big-endian.
    #[must_use]
    pub const fn encode(value: u16) -> [u8; 2] {
        value.to_be_bytes()
    }

    /// Decode 2 big-endian bytes to a `u16`.
    ///
    /// # Errors
    /// Returns a conversion error if the payload is not exactly 2 bytes.
    pub fn decode(bytes: &[u8]) -> Result<u16> {
        expect_len(bytes, 2, "16-bit unsigned")?;
        Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
    }
}

/// DPT 8.x — 2-byte signed integer, big-endian (`-32768..=32767`).
pub mod dpt8 {
    use super::{Result, expect_len};

    /// Encode an `i16` big-endian.
    #[must_use]
    pub const fn encode(value: i16) -> [u8; 2] {
        value.to_be_bytes()
    }

    /// Decode 2 big-endian bytes to an `i16`.
    ///
    /// # Errors
    /// Returns a conversion error if the payload is not exactly 2 bytes.
    pub fn decode(bytes: &[u8]) -> Result<i16> {
        expect_len(bytes, 2, "16-bit signed")?;
        Ok(i16::from_be_bytes([bytes[0], bytes[1]]))
    }
}

// ---------------------------------------------------------------------------
// DPT 9.x — the KNX 2-byte float. The tricky one.
// ---------------------------------------------------------------------------

/// DPT 9.x — the KNX 16-bit floating point, used for temperatures (9.001),
/// humidity (9.007), lux (9.004) and more.
///
/// Big-endian layout:
///
/// ```text
///   bit 15 | bits 14..11 | bits 10..0
///   sign   | exponent E  | mantissa M (11-bit, two's-complement together with sign)
/// ```
///
/// The encoded value is `value = 0.01 * M * 2^E`, where `M` is the signed
/// 12-bit quantity formed by the sign bit and the 11 mantissa bits, so it is
/// between `-671088.64` and `670433.28`. One step further would be `7FFF`, which
/// says that there is no value.
pub mod dpt9 {
    use super::{Result, conv, expect_len};

    /// The smallest value DPT 9 can represent.
    pub const MIN: f64 = -671_088.64;
    /// The largest value DPT 9 can represent.
    pub const MAX: f64 = 670_433.28;
    /// How a device writes that it has no value, in all types of this kind.
    pub const INVALID: [u8; 2] = [0x7f, 0xff];

    /// Encode an `f64` to the 2-byte KNX float.
    ///
    /// The value is scaled by 100, then the smallest exponent `E` (0..=15) is
    /// chosen that fits the scaled value into the signed 11-bit mantissa range
    /// `-2048..=2047`.
    ///
    /// # Errors
    /// Returns a conversion error if `value` is NaN, infinite, or outside
    /// `MIN..=MAX`.
    pub fn encode(value: f64) -> Result<[u8; 2]> {
        if value.is_nan() || value.is_infinite() {
            return Err(conv("value is not finite"));
        }
        if !(MIN..=MAX).contains(&value) {
            return Err(conv(format!("value {value} out of range ({MIN}..={MAX})")));
        }

        // Work on the value scaled by 100.
        let mut scaled = value * 100.0;
        // Exact zero (and anything that rounds to zero) encodes as 0x0000.
        if scaled.round() == 0.0 {
            return Ok([0, 0]);
        }

        let mut exponent: i32 = 0;
        // Halve until the magnitude fits the signed 11-bit mantissa window, and
        // round only then: rounding at each step can end next to the nearest
        // representable value.
        while !(-2048.0..=2047.0).contains(&scaled.round()) {
            scaled /= 2.0;
            exponent += 1;
            if exponent > 15 {
                return Err(conv(format!("value {value} cannot be represented")));
            }
        }

        let mantissa = scaled.round() as i32; // in -2048..=2047
        let sign_bit: u16 = if mantissa < 0 { 0x8000 } else { 0 };
        // Take the low 11 bits of the two's-complement mantissa.
        let mant_bits = (mantissa as u16) & 0x07FF;
        let exp_bits = ((exponent as u16) & 0x0F) << 11;
        let word = sign_bit | exp_bits | mant_bits;
        Ok(word.to_be_bytes())
    }

    /// Decode a 2-byte KNX float to an `f64`.
    ///
    /// # Errors
    /// Returns a conversion error if the payload is not exactly 2 bytes, or
    /// [`INVALID`].
    pub fn decode(bytes: &[u8]) -> Result<f64> {
        expect_len(bytes, 2, "KNX 2-byte float")?;
        if bytes == INVALID {
            return Err(conv("KNX 2-byte float: this says that there is no value"));
        }
        let word = u16::from_be_bytes([bytes[0], bytes[1]]);
        let exponent = i32::from((word >> 11) & 0x0F);
        // Sign-extend the 12-bit (sign + 11) mantissa into an i32.
        let mut mantissa = i32::from(word & 0x07FF);
        if word & 0x8000 != 0 {
            mantissa -= 2048;
        }
        // Divided once, so that it is the number nearest to what was meant.
        Ok(f64::from(mantissa << exponent) / 100.0)
    }
}

// ---------------------------------------------------------------------------
// DPT 10.x — 3-byte time-of-day.
// ---------------------------------------------------------------------------

/// DPT 10.001 — time of day with an optional day-of-week.
///
/// Big-endian 3-byte layout:
///
/// ```text
///   byte0: bits 7..5 = day-of-week (0 = no day, 1 = Mon .. 7 = Sun)
///          bits 4..0 = hour (0..=23)
///   byte1: bits 5..0 = minute (0..=59)   (bits 7..6 reserved, 0)
///   byte2: bits 5..0 = second (0..=59)   (bits 7..6 reserved, 0)
/// ```
pub mod dpt10 {
    use super::{Result, conv, expect_len};

    /// A wall-clock time, with an optional day-of-week (`0` = unspecified).
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Time {
        /// Day of week: `0` = no day, `1` = Monday .. `7` = Sunday.
        pub day: u8,
        /// Hour of day, `0..=23`.
        pub hour: u8,
        /// Minute, `0..=59`.
        pub minute: u8,
        /// Second, `0..=59`.
        pub second: u8,
    }

    /// Encode a [`Time`] into its 3-byte payload.
    ///
    /// # Errors
    /// Returns a conversion error if any field is out of range: `day > 7`,
    /// `hour > 23`, `minute > 59`, or `second > 59`.
    pub fn encode(t: Time) -> Result<[u8; 3]> {
        if t.day > 7 {
            return Err(conv(format!("day-of-week must be 0..=7, got {}", t.day)));
        }
        if t.hour > 23 {
            return Err(conv(format!("hour must be 0..=23, got {}", t.hour)));
        }
        if t.minute > 59 {
            return Err(conv(format!("minute must be 0..=59, got {}", t.minute)));
        }
        if t.second > 59 {
            return Err(conv(format!("second must be 0..=59, got {}", t.second)));
        }
        let byte0 = (t.day << 5) | t.hour;
        Ok([byte0, t.minute, t.second])
    }

    /// Decode a 3-byte payload into a [`Time`].
    ///
    /// # Errors
    /// Returns a conversion error if the payload is not exactly 3 bytes, or if a
    /// decoded field is out of range.
    pub fn decode(bytes: &[u8]) -> Result<Time> {
        expect_len(bytes, 3, "time-of-day")?;
        let day = (bytes[0] >> 5) & 0x07;
        let hour = bytes[0] & 0x1F;
        let minute = bytes[1] & 0x3F;
        let second = bytes[2] & 0x3F;
        let t = Time {
            day,
            hour,
            minute,
            second,
        };
        // Re-validate (encode performs the range checks).
        encode(t)?;
        Ok(t)
    }
}

// ---------------------------------------------------------------------------
// DPT 11.x — 3-byte date.
// ---------------------------------------------------------------------------

/// DPT 11.001 — a calendar date.
///
/// Big-endian 3-byte layout:
///
/// ```text
///   byte0: bits 4..0 = day (1..=31)
///   byte1: bits 3..0 = month (1..=12)
///   byte2: bits 6..0 = year code, where 0..=89 => 2000..=2089 and
///                      90..=99 => 1990..=1999
/// ```
pub mod dpt11 {
    use super::{Result, conv, expect_len};

    /// A calendar date.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Date {
        /// Day of month, `1..=31`.
        pub day: u8,
        /// Month, `1..=12`.
        pub month: u8,
        /// Full year. Supported range is `1990..=1999` and `2000..=2089`.
        pub year: u16,
    }

    /// Encode a [`Date`] into its 3-byte payload.
    ///
    /// # Errors
    /// Returns a conversion error if `day` is outside `1..=31`, `month` is
    /// outside `1..=12`, or `year` is outside the supported `1990..=1999` /
    /// `2000..=2089` ranges.
    pub fn encode(d: Date) -> Result<[u8; 3]> {
        if !(1..=31).contains(&d.day) {
            return Err(conv(format!("day must be 1..=31, got {}", d.day)));
        }
        if !(1..=12).contains(&d.month) {
            return Err(conv(format!("month must be 1..=12, got {}", d.month)));
        }
        let year_code: u8 = match d.year {
            2000..=2089 => (d.year - 2000) as u8,
            1990..=1999 => (d.year - 1990 + 90) as u8,
            other => {
                return Err(conv(format!(
                    "year must be in 1990..=1999 or 2000..=2089, got {other}"
                )));
            }
        };
        Ok([d.day, d.month, year_code])
    }

    /// Decode a 3-byte payload into a [`Date`].
    ///
    /// # Errors
    /// Returns a conversion error if the payload is not exactly 3 bytes, or if a
    /// decoded field is out of range.
    pub fn decode(bytes: &[u8]) -> Result<Date> {
        expect_len(bytes, 3, "date")?;
        let day = bytes[0] & 0x1F;
        let month = bytes[1] & 0x0F;
        let year_code = bytes[2] & 0x7F;
        let year: u16 = match year_code {
            0..=89 => 2000 + u16::from(year_code),
            90..=99 => 1990 + u16::from(year_code - 90),
            other => {
                return Err(conv(format!("year code must be 0..=99, got {other}")));
            }
        };
        let d = Date { day, month, year };
        if !(1..=31).contains(&d.day) {
            return Err(conv(format!("day must be 1..=31, got {}", d.day)));
        }
        if !(1..=12).contains(&d.month) {
            return Err(conv(format!("month must be 1..=12, got {}", d.month)));
        }
        Ok(d)
    }
}

// ---------------------------------------------------------------------------
// DPT 12.x / 13.x — 4-byte integers.
// ---------------------------------------------------------------------------

/// DPT 12.x — 4-byte unsigned integer, big-endian.
pub mod dpt12 {
    use super::{Result, expect_len};

    /// Encode a `u32` big-endian.
    #[must_use]
    pub const fn encode(value: u32) -> [u8; 4] {
        value.to_be_bytes()
    }

    /// Decode 4 big-endian bytes to a `u32`.
    ///
    /// # Errors
    /// Returns a conversion error if the payload is not exactly 4 bytes.
    pub fn decode(bytes: &[u8]) -> Result<u32> {
        expect_len(bytes, 4, "32-bit unsigned")?;
        Ok(u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
}

/// DPT 13.x — 4-byte signed integer, big-endian.
pub mod dpt13 {
    use super::{Result, expect_len};

    /// Encode an `i32` big-endian.
    #[must_use]
    pub const fn encode(value: i32) -> [u8; 4] {
        value.to_be_bytes()
    }

    /// Decode 4 big-endian bytes to an `i32`.
    ///
    /// # Errors
    /// Returns a conversion error if the payload is not exactly 4 bytes.
    pub fn decode(bytes: &[u8]) -> Result<i32> {
        expect_len(bytes, 4, "32-bit signed")?;
        Ok(i32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]))
    }
}

// ---------------------------------------------------------------------------
// DPT 14.x — 4-byte IEEE float.
// ---------------------------------------------------------------------------

/// DPT 14.x — IEEE-754 single-precision float, big-endian.
pub mod dpt14 {
    use super::{Result, conv, expect_len};

    /// Encode an `f32` big-endian.
    ///
    /// # Errors
    /// Returns a conversion error if `value` is not finite (KNX carries only
    /// finite measurements).
    pub fn encode(value: f32) -> Result<[u8; 4]> {
        if !value.is_finite() {
            return Err(conv("value is not finite"));
        }
        Ok(value.to_be_bytes())
    }

    /// Decode 4 big-endian bytes to an `f32`.
    ///
    /// # Errors
    /// Returns a conversion error if the payload is not exactly 4 bytes, or the
    /// decoded value is not finite.
    pub fn decode(bytes: &[u8]) -> Result<f32> {
        expect_len(bytes, 4, "32-bit float")?;
        let v = f32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
        if !v.is_finite() {
            return Err(conv("decoded value is not finite"));
        }
        Ok(v)
    }
}

// ---------------------------------------------------------------------------
// DPT 16.x — 14-byte string.
// ---------------------------------------------------------------------------

/// DPT 16.x — a fixed 14-byte character string (16.000 ASCII, 16.001 latin-1),
/// null-padded on the right.
pub mod dpt16 {
    use super::{Result, conv};

    /// The fixed payload width in bytes.
    pub const LEN: usize = 14;

    /// Encode a string into a fixed 14-byte, null-padded payload.
    ///
    /// # Errors
    /// Returns a conversion error if the text is longer than 14 bytes, or
    /// contains a byte outside latin-1 (`0..=255`, which all `u8` are — so the
    /// only real failure is over-length / an embedded NUL).
    pub fn encode(text: &str) -> Result<[u8; LEN]> {
        let raw = text.as_bytes();
        if raw.len() > LEN {
            return Err(conv(format!(
                "text is {} bytes, the limit is {LEN}",
                raw.len()
            )));
        }
        if raw.contains(&0) {
            return Err(conv("text contains an embedded NUL"));
        }
        let mut out = [0u8; LEN];
        out[..raw.len()].copy_from_slice(raw);
        Ok(out)
    }

    /// Decode a 14-byte payload to a trimmed string, stopping at the first NUL.
    ///
    /// # Errors
    /// Returns a conversion error if the payload is not exactly 14 bytes or the
    /// content is not valid UTF-8 (we accept ASCII / UTF-8; latin-1 high bytes
    /// that are not valid UTF-8 are rejected rather than silently mangled).
    pub fn decode(bytes: &[u8]) -> Result<String> {
        if bytes.len() != LEN {
            return Err(conv(format!(
                "string payload must be {LEN} bytes, got {}",
                bytes.len()
            )));
        }
        let end = bytes.iter().position(|&b| b == 0).unwrap_or(LEN);
        core::str::from_utf8(&bytes[..end])
            .map(str::to_owned)
            .map_err(|_| conv("string payload is not valid text"))
    }

    /// Decode a 14-byte payload as Latin-1 (DPT 16.001), in which every byte
    /// is a character, except for those that are zero. ASCII (16.000) is a part
    /// of it.
    ///
    /// # Errors
    /// Returns a conversion error if the payload is not exactly 14 bytes.
    pub fn decode_latin1(bytes: &[u8]) -> Result<String> {
        super::expect_len(bytes, LEN, "string")?;
        let text = bytes.iter().filter(|byte| **byte != 0);
        Ok(text.map(|byte| char::from(*byte)).collect())
    }
}

// ---------------------------------------------------------------------------
// DPT 17.x / 18.x — scenes.
// ---------------------------------------------------------------------------

/// DPT 17.001 — the number of a scene. People count from 1 to 64, the bus from
/// 0 to 63.
pub mod dpt17 {
    use super::{Result, conv, expect_len};

    /// The largest number of a scene.
    pub const MAX: u8 = 64;

    /// Encode the scene `number`, from 1 to 64.
    ///
    /// # Errors
    /// Returns a conversion error for any other number.
    pub fn encode(number: u8) -> Result<u8> {
        if (1..=MAX).contains(&number) {
            Ok(number - 1)
        } else {
            Err(conv(format!("a scene is 1..={MAX}, got {number}")))
        }
    }

    /// Decode a 1-byte payload to the number of a scene, from 1 to 64.
    ///
    /// # Errors
    /// Returns a conversion error if the payload is not exactly 1 byte, or if
    /// one of the two bits in front of the number is set.
    pub fn decode(bytes: &[u8]) -> Result<u8> {
        expect_len(bytes, 1, "scene number")?;
        match bytes[0] {
            number @ 0..MAX => Ok(number + 1),
            other => Err(conv(format!("scene number uses 6 bits, got {other}"))),
        }
    }
}

/// DPT 18.001 — call a scene, or have the devices learn it as they are now.
pub mod dpt18 {
    use super::{Result, dpt17, expect_len};

    /// What is to be done with which scene.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct SceneControl {
        /// `true` to keep the present state as this scene, `false` to call it.
        pub learn: bool,
        /// From 1 to 64.
        pub number: u8,
    }

    /// Encode into one byte.
    ///
    /// # Errors
    /// Returns a conversion error if the number is not 1 to 64.
    pub fn encode(control: SceneControl) -> Result<u8> {
        let number = dpt17::encode(control.number)?;
        Ok(if control.learn { number | 0x80 } else { number })
    }

    /// Decode a 1-byte payload.
    ///
    /// # Errors
    /// Returns a conversion error if the payload is not exactly 1 byte.
    pub fn decode(bytes: &[u8]) -> Result<SceneControl> {
        expect_len(bytes, 1, "scene control")?;
        Ok(SceneControl {
            learn: bytes[0] & 0x80 != 0,
            number: (bytes[0] & 0x3F) + 1,
        })
    }
}

// ---------------------------------------------------------------------------
// DPT 20.x — modes of heating and cooling.
// ---------------------------------------------------------------------------

/// DPT 20.102 and 20.105 — the modes of a thermostat, and the status byte that
/// many of them send, which has no number of its own.
pub mod dpt20 {
    use super::{Result, conv, expect_len};

    /// DPT 20.102 — how warm it is meant to be.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum OperationMode {
        Auto,
        Comfort,
        Standby,
        Economy,
        BuildingProtection,
    }

    impl OperationMode {
        /// All of them, by their number on the bus.
        pub const ALL: [Self; 5] = [
            Self::Auto,
            Self::Comfort,
            Self::Standby,
            Self::Economy,
            Self::BuildingProtection,
        ];

        /// Encode into one byte.
        #[must_use]
        pub const fn encode(self) -> u8 {
            self as u8
        }

        /// Decode a 1-byte payload.
        ///
        /// # Errors
        /// Returns a conversion error if the payload is not exactly 1 byte, or
        /// if there is no mode with this number.
        pub fn decode(bytes: &[u8]) -> Result<Self> {
            expect_len(bytes, 1, "operation mode")?;
            let mode = Self::ALL.get(usize::from(bytes[0]));
            mode.copied()
                .ok_or_else(|| conv(format!("there is no operation mode {}", bytes[0])))
        }
    }

    /// DPT 20.105 — what a thermostat does: heat, cool, or something else.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum ControllerMode {
        Auto = 0,
        Heat = 1,
        MorningWarmup = 2,
        Cool = 3,
        NightPurge = 4,
        Precool = 5,
        Off = 6,
        Test = 7,
        EmergencyHeat = 8,
        FanOnly = 9,
        FreeCool = 10,
        Ice = 11,
        MaximumHeatingMode = 12,
        EconomicHeatCoolMode = 13,
        Dehumidification = 14,
        CalibrationMode = 15,
        EmergencyCoolMode = 16,
        EmergencySteamMode = 17,
        NoDem = 20,
    }

    impl ControllerMode {
        /// All of them, by their number on the bus.
        pub const ALL: [Self; 19] = [
            Self::Auto,
            Self::Heat,
            Self::MorningWarmup,
            Self::Cool,
            Self::NightPurge,
            Self::Precool,
            Self::Off,
            Self::Test,
            Self::EmergencyHeat,
            Self::FanOnly,
            Self::FreeCool,
            Self::Ice,
            Self::MaximumHeatingMode,
            Self::EconomicHeatCoolMode,
            Self::Dehumidification,
            Self::CalibrationMode,
            Self::EmergencyCoolMode,
            Self::EmergencySteamMode,
            Self::NoDem,
        ];

        /// Encode into one byte.
        #[must_use]
        pub const fn encode(self) -> u8 {
            self as u8
        }

        /// Decode a 1-byte payload.
        ///
        /// # Errors
        /// Returns a conversion error if the payload is not exactly 1 byte, or
        /// if there is no mode with this number.
        pub fn decode(bytes: &[u8]) -> Result<Self> {
            expect_len(bytes, 1, "controller mode")?;
            let mut all = Self::ALL.iter();
            all.find(|mode| mode.encode() == bytes[0])
                .copied()
                .ok_or_else(|| conv(format!("there is no controller mode {}", bytes[0])))
        }
    }

    /// The status byte of a thermostat (KNX AN097): one bit for each mode of
    /// operation, and what it does at the moment.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Status {
        pub mode: OperationMode,
        /// `true` while it heats, `false` while it cools.
        pub heating: bool,
        /// The other bits as they came: dew point, inactive, frost alarm.
        pub others: u8,
    }

    impl Status {
        const OTHERS: u8 = 0xD0;

        /// Encode into one byte.
        #[must_use]
        pub const fn encode(self) -> u8 {
            let mode = match self.mode {
                OperationMode::Auto => 0,
                OperationMode::Comfort => 0x01,
                OperationMode::Standby => 0x02,
                OperationMode::Economy => 0x04,
                OperationMode::BuildingProtection => 0x08,
            };
            mode | (self.heating as u8) << 5 | (self.others & Self::OTHERS)
        }

        /// Decode a 1-byte payload. With several modes at once the first one
        /// counts, as in xknx (`DPTHVACStatus`).
        ///
        /// # Errors
        /// Returns a conversion error if the payload is not exactly 1 byte.
        pub fn decode(bytes: &[u8]) -> Result<Self> {
            expect_len(bytes, 1, "thermostat status")?;
            let is_set = |bit: u8| bytes[0] & bit != 0;
            let modes = [
                (0x01, OperationMode::Comfort),
                (0x02, OperationMode::Standby),
                (0x04, OperationMode::Economy),
                (0x08, OperationMode::BuildingProtection),
            ];
            let mode = modes.into_iter().find(|(bit, _)| is_set(*bit));
            Ok(Self {
                mode: mode.map_or(OperationMode::Auto, |(_, mode)| mode),
                heating: is_set(0x20),
                others: bytes[0] & Self::OTHERS,
            })
        }
    }
}

// ---------------------------------------------------------------------------
// DPT 29.x — 8-byte integers.
// ---------------------------------------------------------------------------

/// DPT 29.x — 8-byte signed integer, big-endian: meters that count for long.
pub mod dpt29 {
    use super::{Result, conv};

    /// Encode an `i64` big-endian.
    #[must_use]
    pub const fn encode(value: i64) -> [u8; 8] {
        value.to_be_bytes()
    }

    /// Decode 8 big-endian bytes to an `i64`.
    ///
    /// # Errors
    /// Returns a conversion error if the payload is not exactly 8 bytes.
    pub fn decode(bytes: &[u8]) -> Result<i64> {
        let bytes = <[u8; 8]>::try_from(bytes).map_err(|_| {
            conv(format!(
                "64-bit signed: expected 8 bytes, got {}",
                bytes.len()
            ))
        })?;
        Ok(i64::from_be_bytes(bytes))
    }
}

// ---------------------------------------------------------------------------
// DPT 232.x, 242.x and 251.x — colors, and 234.x between them.
// ---------------------------------------------------------------------------

/// DPT 232.600: red, green and blue.
pub mod dpt232 {
    use super::{Result, expect_len};

    #[must_use]
    pub const fn encode(color: [u8; 3]) -> [u8; 3] {
        color
    }

    /// # Errors
    /// There are not three bytes.
    pub fn decode(bytes: &[u8]) -> Result<[u8; 3]> {
        expect_len(bytes, 3, "DPT 232")?;
        Ok([bytes[0], bytes[1], bytes[2]])
    }
}

/// DPT 234.x — two letters for a language (234.001) or a region (234.002).
pub mod dpt234 {
    use super::{Result, conv, expect_len};

    /// The letters, as small ones: `de`. Whether a device sends small or large
    /// ones makes no difference.
    ///
    /// # Errors
    /// There are not two letters.
    pub fn decode(bytes: &[u8]) -> Result<String> {
        expect_len(bytes, 2, "DPT 234")?;
        if !bytes.iter().all(u8::is_ascii_alphabetic) {
            return Err(conv("DPT 234: these are not two letters"));
        }
        let letters = bytes.iter().map(u8::to_ascii_lowercase);
        Ok(letters.map(char::from).collect())
    }
}

/// DPT 242.600: a point of the CIE 1931 color space and a brightness.
pub mod dpt242 {
    use super::{Result, conv, expect_len};

    /// What is `None` stays as it is.
    #[derive(Debug, Clone, Copy, PartialEq)]
    pub struct Xyy {
        /// `x` and `y`, both from 0 to 1.
        pub point: Option<(f64, f64)>,
        pub brightness: Option<u8>,
    }

    const POINT: u8 = 2;
    const BRIGHTNESS: u8 = 1;

    /// # Errors
    /// The point is not between 0 and 1.
    pub fn encode(color: Xyy) -> Result<[u8; 6]> {
        let (x, y) = color.point.unwrap_or_default();
        if !((0.0..=1.0).contains(&x) && (0.0..=1.0).contains(&y)) {
            return Err(conv(format!("DPT 242: ({x}, {y}) is not between 0 and 1")));
        }
        let axis = |value: f64| ((value * 65535.0).round_ties_even() as u16).to_be_bytes();
        let ([x0, x1], [y0, y1]) = (axis(x), axis(y));
        let point = if color.point.is_some() { POINT } else { 0 };
        let brightness = color.brightness.map_or(0, |_| BRIGHTNESS);
        let is_valid = point | brightness;
        Ok([x0, x1, y0, y1, color.brightness.unwrap_or(0), is_valid])
    }

    /// The point with five digits: more are not in it.
    ///
    /// # Errors
    /// There are not six bytes.
    pub fn decode(bytes: &[u8]) -> Result<Xyy> {
        expect_len(bytes, 6, "DPT 242")?;
        let axis = |high: u8, low: u8| {
            let value = f64::from(u16::from_be_bytes([high, low])) / 65535.0;
            (value * 100_000.0).round_ties_even() / 100_000.0
        };
        let point = (axis(bytes[0], bytes[1]), axis(bytes[2], bytes[3]));
        Ok(Xyy {
            point: (bytes[5] & POINT != 0).then_some(point),
            brightness: (bytes[5] & BRIGHTNESS != 0).then_some(bytes[4]),
        })
    }
}

/// DPT 251.600: red, green, blue and white.
pub mod dpt251 {
    use super::{Result, expect_len};

    /// Red, green, blue and white. What is `None` stays as it is.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub struct Rgbw(pub [Option<u8>; 4]);

    impl Rgbw {
        #[must_use]
        pub fn all(color: [u8; 4]) -> Self {
            Self(color.map(Some))
        }
    }

    /// The bit that says that a part is meant: 8 for red, 1 for white.
    const fn bit(part: usize) -> u8 {
        8 >> part
    }

    #[must_use]
    pub fn encode(color: Rgbw) -> [u8; 6] {
        let mut bytes = [0; 6];
        for (part, value) in color.0.into_iter().enumerate() {
            if let Some(value) = value {
                bytes[part] = value;
                bytes[5] |= bit(part);
            }
        }
        bytes
    }

    /// # Errors
    /// There are not six bytes.
    pub fn decode(bytes: &[u8]) -> Result<Rgbw> {
        expect_len(bytes, 6, "DPT 251")?;
        Ok(Rgbw(std::array::from_fn(|part| {
            (bytes[5] & bit(part) != 0).then_some(bytes[part])
        })))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = core::result::Result<(), Box<dyn std::error::Error>>;

    // ---- DPT 1 ----------------------------------------------------------
    #[test]
    fn dpt1_roundtrip_and_reject() -> TestResult {
        assert_eq!(dpt1::encode(true), 1);
        assert_eq!(dpt1::encode(false), 0);
        assert!(dpt1::decode(1)?);
        assert!(!dpt1::decode(0)?);
        assert!(dpt1::decode(2).is_err());
        Ok(())
    }

    // ---- DPT 2 ----------------------------------------------------------
    #[test]
    fn dpt2_controlled_roundtrip() -> TestResult {
        for control in [false, true] {
            for value in [false, true] {
                let c = dpt2::Controlled { control, value };
                let byte = dpt2::encode(c);
                assert_eq!(dpt2::decode(byte)?, c);
            }
        }
        // priority "on" is 0b11.
        assert_eq!(
            dpt2::encode(dpt2::Controlled {
                control: true,
                value: true
            }),
            0b11
        );
        assert!(dpt2::decode(0b100).is_err());
        Ok(())
    }

    // ---- DPT 3 ----------------------------------------------------------
    #[test]
    fn dpt3_dimming_direction_and_step() -> TestResult {
        use dpt3::{Control, Direction};
        let up = Control {
            direction: Direction::Up,
            step_code: 1,
        };
        let byte = dpt3::encode(up)?;
        assert_eq!(byte, 0b1001); // direction bit set + step 1
        assert_eq!(dpt3::decode(byte)?, up);

        let down = Control {
            direction: Direction::Down,
            step_code: 7,
        };
        assert_eq!(dpt3::encode(down)?, 0b0111);

        let stop = dpt3::decode(0b1000)?;
        assert!(stop.is_stop());
        Ok(())
    }

    #[test]
    fn dpt3_rejects_over_range() {
        use dpt3::{Control, Direction};
        assert!(
            dpt3::encode(Control {
                direction: Direction::Up,
                step_code: 8
            })
            .is_err()
        );
        assert!(dpt3::decode(0b10000).is_err());
    }

    // ---- DPT 5 ----------------------------------------------------------
    #[test]
    fn dpt5_scaling_endpoints_and_rounding() -> TestResult {
        assert_eq!(dpt5::encode_scaling(0.0)?, 0);
        assert_eq!(dpt5::encode_scaling(100.0)?, 255);
        // 50% -> 127.5 -> rounds half up to 128.
        assert_eq!(dpt5::encode_scaling(50.0)?, 128);
        // 1% -> 2.55 -> 3 (round, not truncate).
        assert_eq!(dpt5::encode_scaling(1.0)?, 3);
        // round-trip the byte endpoints.
        assert!((dpt5::decode_scaling(0) - 0.0).abs() < 1e-9);
        assert!((dpt5::decode_scaling(255) - 100.0).abs() < 1e-9);
        assert!((dpt5::decode_scaling(128) - 50.196_078).abs() < 1e-3);
        Ok(())
    }

    #[test]
    fn dpt5_scaling_rejects_out_of_range() {
        assert!(dpt5::encode_scaling(-0.1).is_err());
        assert!(dpt5::encode_scaling(100.1).is_err());
        assert!(dpt5::encode_scaling(f64::NAN).is_err());
    }

    #[test]
    fn dpt5_angle_endpoints() -> TestResult {
        assert_eq!(dpt5::encode_angle(0.0)?, 0);
        assert_eq!(dpt5::encode_angle(360.0)?, 255);
        // 180 deg -> 127.5 -> 128.
        assert_eq!(dpt5::encode_angle(180.0)?, 128);
        assert!(dpt5::encode_angle(361.0).is_err());
        Ok(())
    }

    #[test]
    fn dpt5_raw_identity() {
        assert_eq!(dpt5::encode_raw(200), 200);
        assert_eq!(dpt5::decode_raw(200), 200);
    }

    // ---- DPT 6 ----------------------------------------------------------
    #[test]
    fn dpt6_signed_roundtrip() -> TestResult {
        for v in [-128i8, -1, 0, 1, 127] {
            assert_eq!(dpt6::decode(&dpt6::encode(v))?, v);
        }
        assert_eq!(dpt6::encode(-1), [0xFF]);
        assert!(dpt6::decode(&[1, 2]).is_err());
        Ok(())
    }

    // ---- DPT 7 / 8 ------------------------------------------------------
    #[test]
    fn dpt7_unsigned16_roundtrip() -> TestResult {
        assert_eq!(dpt7::encode(0x1234), [0x12, 0x34]);
        assert_eq!(dpt7::decode(&[0x12, 0x34])?, 0x1234);
        assert_eq!(dpt7::decode(&dpt7::encode(65535))?, 65535);
        assert!(dpt7::decode(&[0x12]).is_err());
        Ok(())
    }

    #[test]
    fn dpt8_signed16_roundtrip() -> TestResult {
        for v in [i16::MIN, -1, 0, 1, i16::MAX] {
            assert_eq!(dpt8::decode(&dpt8::encode(v))?, v);
        }
        assert_eq!(dpt8::encode(-1), [0xFF, 0xFF]);
        assert!(dpt8::decode(&[0]).is_err());
        Ok(())
    }

    // ---- DPT 9 (the float) ---------------------------------------------
    #[test]
    fn dpt9_zero() -> TestResult {
        assert_eq!(dpt9::encode(0.0)?, [0x00, 0x00]);
        assert!(dpt9::decode(&[0x00, 0x00])?.abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn dpt9_known_temperature_21c() -> TestResult {
        // 21.0 deg C is the canonical worked example: 0x0C1A.
        let bytes = dpt9::encode(21.0)?;
        assert_eq!(bytes, [0x0C, 0x1A], "21.0 C must encode to 0x0C1A");
        assert!((dpt9::decode(&bytes)? - 21.0).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn dpt9_known_zero_point_zero_one() -> TestResult {
        // smallest step: 0.01 -> mantissa 1, exp 0 -> 0x0001.
        let bytes = dpt9::encode(0.01)?;
        assert_eq!(bytes, [0x00, 0x01]);
        assert!((dpt9::decode(&bytes)? - 0.01).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn dpt9_negative_values() -> TestResult {
        // -10.0 deg C, a frost set-point.
        let bytes = dpt9::encode(-10.0)?;
        assert!((dpt9::decode(&bytes)? + 10.0).abs() < 0.01);
        // exact negative small value -0.01 -> mantissa -1.
        let small = dpt9::encode(-0.01)?;
        assert!((dpt9::decode(&small)? + 0.01).abs() < 1e-9);
        Ok(())
    }

    #[test]
    fn dpt9_large_value_uses_exponent() -> TestResult {
        // a high lux reading exercises a non-zero exponent path.
        let v = 50_000.0;
        let bytes = dpt9::encode(v)?;
        let back = dpt9::decode(&bytes)?;
        // representation is lossy at this magnitude; within one quantum step.
        assert!((back - v).abs() <= 40.96, "got {back}");
        Ok(())
    }

    #[test]
    fn dpt9_roundtrip_sweep() -> TestResult {
        // The KNX float quantizes by 0.01 * 2^exp, so larger magnitudes carry a
        // coarser step. We tolerate one quantum (a tiny fraction of the value).
        for &v in &[-273.15, -40.0, -0.5, 0.0, 0.5, 21.5, 37.0, 100.0, 1000.0] {
            let bytes = dpt9::encode(v)?;
            let back = dpt9::decode(&bytes)?;
            let tolerance = (v.abs() * 0.001).max(0.01) + 0.16;
            assert!((back - v).abs() <= tolerance, "v={v} back={back}");
        }
        Ok(())
    }

    #[test]
    fn dpt9_rejects_out_of_range_and_nan() {
        assert!(dpt9::encode(1_000_000.0).is_err());
        assert!(dpt9::encode(-1_000_000.0).is_err());
        assert!(dpt9::encode(f64::NAN).is_err());
        assert!(dpt9::encode(f64::INFINITY).is_err());
        assert!(dpt9::decode(&[0x00]).is_err());
    }

    // ---- DPT 12 / 13 ----------------------------------------------------
    #[test]
    fn dpt12_unsigned32_roundtrip() -> TestResult {
        assert_eq!(dpt12::decode(&dpt12::encode(0xDEAD_BEEF))?, 0xDEAD_BEEF);
        assert!(dpt12::decode(&[1, 2, 3]).is_err());
        Ok(())
    }

    #[test]
    fn dpt13_signed32_roundtrip() -> TestResult {
        for v in [i32::MIN, -1, 0, 1, i32::MAX] {
            assert_eq!(dpt13::decode(&dpt13::encode(v))?, v);
        }
        assert!(dpt13::decode(&[1, 2, 3, 4, 5]).is_err());
        Ok(())
    }

    // ---- DPT 14 ---------------------------------------------------------
    #[test]
    fn dpt14_float_roundtrip() -> TestResult {
        let v = core::f32::consts::PI;
        let bytes = dpt14::encode(v)?;
        assert!((dpt14::decode(&bytes)? - v).abs() < 1e-6);
        let exact = dpt14::decode(&dpt14::encode(-42.5)?)?;
        assert_eq!(exact.to_bits(), (-42.5_f32).to_bits());
        Ok(())
    }

    #[test]
    fn dpt14_rejects_nonfinite_and_bad_len() {
        assert!(dpt14::encode(f32::NAN).is_err());
        assert!(dpt14::encode(f32::INFINITY).is_err());
        assert!(dpt14::decode(&[1, 2, 3]).is_err());
    }

    // ---- DPT 16 ---------------------------------------------------------
    #[test]
    fn dpt16_string_roundtrip_and_padding() -> TestResult {
        let bytes = dpt16::encode("Kitchen")?;
        assert_eq!(bytes.len(), 14);
        assert_eq!(&bytes[..7], b"Kitchen");
        assert_eq!(bytes[7], 0); // null-padded
        assert_eq!(dpt16::decode(&bytes)?, "Kitchen");
        Ok(())
    }

    #[test]
    fn dpt16_rejects_overlong_and_bad_len() -> TestResult {
        assert!(dpt16::encode("this is far too long").is_err());
        assert!(dpt16::decode(&[0u8; 13]).is_err());
        // exactly 14 chars is fine.
        assert_eq!(dpt16::encode("ABCDEFGHIJKLMN")?.len(), 14);
        Ok(())
    }

    // ---- DPT 10 ---------------------------------------------------------
    #[test]
    fn dpt10_time_roundtrip() -> TestResult {
        let t = dpt10::Time {
            day: 3,
            hour: 13,
            minute: 45,
            second: 30,
        };
        assert_eq!(dpt10::encode(t)?, [0x6D, 0x2D, 0x1E]);
        assert_eq!(dpt10::decode(&[0x6D, 0x2D, 0x1E])?, t);
        Ok(())
    }

    #[test]
    fn dpt10_time_rejects() {
        assert!(
            dpt10::encode(dpt10::Time {
                day: 8,
                hour: 0,
                minute: 0,
                second: 0
            })
            .is_err()
        );
        assert!(dpt10::decode(&[0, 0]).is_err());
    }

    // ---- DPT 11 ---------------------------------------------------------
    #[test]
    fn dpt11_date_roundtrip() -> TestResult {
        let d = dpt11::Date {
            day: 15,
            month: 3,
            year: 2024,
        };
        assert_eq!(dpt11::encode(d)?, [0x0F, 0x03, 0x18]);
        assert_eq!(dpt11::decode(&[0x0F, 0x03, 0x18])?, d);
        // 90s-era year code maps back to 19xx.
        assert_eq!(dpt11::decode(&[0x01, 0x01, 95])?.year, 1995);
        // round-trip a 1990s year through encode too.
        assert_eq!(
            dpt11::encode(dpt11::Date {
                day: 1,
                month: 1,
                year: 1995
            })?,
            [0x01, 0x01, 95]
        );
        Ok(())
    }

    #[test]
    fn dpt11_date_rejects() {
        assert!(
            dpt11::encode(dpt11::Date {
                day: 0,
                month: 1,
                year: 2024
            })
            .is_err()
        );
        assert!(
            dpt11::encode(dpt11::Date {
                day: 1,
                month: 1,
                year: 1899
            })
            .is_err()
        );
        assert!(dpt11::decode(&[1, 1]).is_err());
    }
}
