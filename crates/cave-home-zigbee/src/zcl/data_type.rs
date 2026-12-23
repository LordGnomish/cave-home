// SPDX-License-Identifier: Apache-2.0
//! ZCL data types — ZCL revision 8 (07-5123-08), 2.6.2.
//!
//! All types of Table 2-11 are known by their length, so that an attribute
//! nobody here has a use for does not hide those behind it in a report. The
//! ones the clusters of this crate use have a value of their own in
//! [`AttributeValue`], the others are [`AttributeValue::Raw`].

use crate::error::{Result, ZigbeeError};

/// The identifiers of Table 2-11.
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum ZclDataType {
    NoData = 0x00,
    Data8 = 0x08,
    Data16 = 0x09,
    Data24 = 0x0a,
    Data32 = 0x0b,
    Data40 = 0x0c,
    Data48 = 0x0d,
    Data56 = 0x0e,
    Data64 = 0x0f,
    Boolean = 0x10,
    Bitmap8 = 0x18,
    Bitmap16 = 0x19,
    Bitmap24 = 0x1a,
    Bitmap32 = 0x1b,
    Bitmap40 = 0x1c,
    Bitmap48 = 0x1d,
    Bitmap56 = 0x1e,
    Bitmap64 = 0x1f,
    Uint8 = 0x20,
    Uint16 = 0x21,
    Uint24 = 0x22,
    Uint32 = 0x23,
    Uint40 = 0x24,
    Uint48 = 0x25,
    Uint56 = 0x26,
    Uint64 = 0x27,
    Int8 = 0x28,
    Int16 = 0x29,
    Int24 = 0x2a,
    Int32 = 0x2b,
    Int40 = 0x2c,
    Int48 = 0x2d,
    Int56 = 0x2e,
    Int64 = 0x2f,
    Enum8 = 0x30,
    Enum16 = 0x31,
    Semi = 0x38,
    Single = 0x39,
    Double = 0x3a,
    OctetString = 0x41,
    CharString = 0x42,
    LongOctetString = 0x43,
    LongCharString = 0x44,
    Array = 0x48,
    Structure = 0x4c,
    Set = 0x50,
    Bag = 0x51,
    TimeOfDay = 0xe0,
    Date = 0xe1,
    UtcTime = 0xe2,
    ClusterId = 0xe8,
    AttributeId = 0xe9,
    BacnetOid = 0xea,
    IeeeAddress = 0xf0,
    SecurityKey = 0xf1,
    /// The type is not known. It has no length and no value.
    Unknown = 0xff,
}

/// How deep types with other types in them are read.
const DEEPEST: u8 = 4;

impl ZclDataType {
    /// Decode the data-type byte.
    ///
    /// # Errors
    /// Returns [`ZigbeeError::Zcl`] for a byte that is not in the table.
    pub fn from_byte(b: u8) -> Result<Self> {
        Ok(match b {
            0x00 => Self::NoData,
            0x08 => Self::Data8,
            0x09 => Self::Data16,
            0x0a => Self::Data24,
            0x0b => Self::Data32,
            0x0c => Self::Data40,
            0x0d => Self::Data48,
            0x0e => Self::Data56,
            0x0f => Self::Data64,
            0x10 => Self::Boolean,
            0x18 => Self::Bitmap8,
            0x19 => Self::Bitmap16,
            0x1a => Self::Bitmap24,
            0x1b => Self::Bitmap32,
            0x1c => Self::Bitmap40,
            0x1d => Self::Bitmap48,
            0x1e => Self::Bitmap56,
            0x1f => Self::Bitmap64,
            0x20 => Self::Uint8,
            0x21 => Self::Uint16,
            0x22 => Self::Uint24,
            0x23 => Self::Uint32,
            0x24 => Self::Uint40,
            0x25 => Self::Uint48,
            0x26 => Self::Uint56,
            0x27 => Self::Uint64,
            0x28 => Self::Int8,
            0x29 => Self::Int16,
            0x2a => Self::Int24,
            0x2b => Self::Int32,
            0x2c => Self::Int40,
            0x2d => Self::Int48,
            0x2e => Self::Int56,
            0x2f => Self::Int64,
            0x30 => Self::Enum8,
            0x31 => Self::Enum16,
            0x38 => Self::Semi,
            0x39 => Self::Single,
            0x3a => Self::Double,
            0x41 => Self::OctetString,
            0x42 => Self::CharString,
            0x43 => Self::LongOctetString,
            0x44 => Self::LongCharString,
            0x48 => Self::Array,
            0x4c => Self::Structure,
            0x50 => Self::Set,
            0x51 => Self::Bag,
            0xe0 => Self::TimeOfDay,
            0xe1 => Self::Date,
            0xe2 => Self::UtcTime,
            0xe8 => Self::ClusterId,
            0xe9 => Self::AttributeId,
            0xea => Self::BacnetOid,
            0xf0 => Self::IeeeAddress,
            0xf1 => Self::SecurityKey,
            0xff => Self::Unknown,
            other => return Err(ZigbeeError::Zcl(format!("unknown data-type 0x{other:02x}"))),
        })
    }

    /// Encoded length, when fixed.
    #[must_use]
    pub const fn fixed_size(self) -> Option<usize> {
        Some(match self {
            Self::NoData | Self::Unknown => 0,
            Self::Data8
            | Self::Boolean
            | Self::Bitmap8
            | Self::Uint8
            | Self::Int8
            | Self::Enum8 => 1,
            Self::Data16
            | Self::Bitmap16
            | Self::Uint16
            | Self::Int16
            | Self::Enum16
            | Self::Semi
            | Self::ClusterId
            | Self::AttributeId => 2,
            Self::Data24 | Self::Bitmap24 | Self::Uint24 | Self::Int24 => 3,
            Self::Data32
            | Self::Bitmap32
            | Self::Uint32
            | Self::Int32
            | Self::Single
            | Self::TimeOfDay
            | Self::Date
            | Self::UtcTime
            | Self::BacnetOid => 4,
            Self::Data40 | Self::Bitmap40 | Self::Uint40 | Self::Int40 => 5,
            Self::Data48 | Self::Bitmap48 | Self::Uint48 | Self::Int48 => 6,
            Self::Data56 | Self::Bitmap56 | Self::Uint56 | Self::Int56 => 7,
            Self::Data64
            | Self::Bitmap64
            | Self::Uint64
            | Self::Int64
            | Self::Double
            | Self::IeeeAddress => 8,
            Self::SecurityKey => 16,
            Self::OctetString
            | Self::CharString
            | Self::LongOctetString
            | Self::LongCharString
            | Self::Array
            | Self::Structure
            | Self::Set
            | Self::Bag => return None,
        })
    }

    /// Whether values of this type can be more or less than others: such an
    /// attribute is reported by how much it has changed (2.6.2.2, 2.5.11.2.3).
    #[must_use]
    pub const fn is_analog(self) -> bool {
        matches!(self as u8, 0x20..=0x2f | 0x38..=0x3a | 0xe0..=0xe2)
    }

    const fn is_unsigned(self) -> bool {
        matches!(self as u8, 0x20..=0x27)
    }

    const fn is_signed(self) -> bool {
        matches!(self as u8, 0x28..=0x2f)
    }

    /// How many of `bytes` a value of this type takes, for a type without a
    /// fixed length (2.6.2.12 to 2.6.2.17).
    fn measure(self, bytes: &[u8], depth: u8) -> Result<usize> {
        if let Some(size) = self.fixed_size() {
            return Ok(size);
        }
        if depth == 0 {
            return Err(ZigbeeError::Zcl("types within types within types".into()));
        }
        let long = || -> Result<u16> { Ok(u16::from_le_bytes([at(bytes, 0)?, at(bytes, 1)?])) };
        Ok(match self {
            // The count 0xff, or 0xffff, says that there is no value.
            Self::OctetString | Self::CharString => match at(bytes, 0)? {
                0xff => 1,
                count => 1 + usize::from(count),
            },
            Self::LongOctetString | Self::LongCharString => match long()? {
                0xffff => 2,
                count => 2 + usize::from(count),
            },
            Self::Structure => {
                let count = long()?;
                let mut used = 2;
                for _ in 0..if count == 0xffff { 0 } else { count } {
                    let element = Self::from_byte(at(bytes, used)?)?;
                    used += 1;
                    used += element.measure(bytes.get(used..).unwrap_or_default(), depth - 1)?;
                }
                used
            }
            // Array, set and bag: one type for all elements.
            _ => {
                let element = Self::from_byte(at(bytes, 0)?)?;
                let count = u16::from_le_bytes([at(bytes, 1)?, at(bytes, 2)?]);
                let mut used = 3;
                for _ in 0..if count == 0xffff { 0 } else { count } {
                    let size = element.measure(bytes.get(used..).unwrap_or_default(), depth - 1)?;
                    if size == 0 {
                        break;
                    }
                    used += size;
                    if used > bytes.len() {
                        break;
                    }
                }
                used
            }
        })
    }
}

fn at(bytes: &[u8], place: usize) -> Result<u8> {
    bytes.get(place).copied().ok_or(ZigbeeError::Truncated {
        need: place + 1,
        have: bytes.len(),
    })
}

/// Decoded ZCL attribute value.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum AttributeValue {
    /// Boolean — `0` ⇒ false, `1` ⇒ true.
    Boolean(bool),
    /// Unsigned 8.
    Uint8(u8),
    /// Unsigned 16.
    Uint16(u16),
    /// Unsigned 32.
    Uint32(u32),
    /// Signed 8.
    Int8(i8),
    /// Signed 16.
    Int16(i16),
    /// 8-bit enumeration.
    Enum8(u8),
    /// Character string.
    CharString(String),
    /// A value of any other type, with its bytes as they are on the air.
    Raw(ZclDataType, Vec<u8>),
}

impl AttributeValue {
    /// ZCL data type tag for this value.
    #[must_use]
    pub const fn data_type(&self) -> ZclDataType {
        match self {
            Self::Boolean(_) => ZclDataType::Boolean,
            Self::Uint8(_) => ZclDataType::Uint8,
            Self::Uint16(_) => ZclDataType::Uint16,
            Self::Uint32(_) => ZclDataType::Uint32,
            Self::Int8(_) => ZclDataType::Int8,
            Self::Int16(_) => ZclDataType::Int16,
            Self::Enum8(_) => ZclDataType::Enum8,
            Self::CharString(_) => ZclDataType::CharString,
            Self::Raw(data_type, _) => *data_type,
        }
    }

    /// The number in a value without a sign: an integer, an enumeration, a
    /// bitmap, a boolean. `None` for other types, and for the value that means
    /// that there is none (Table 2-11, "Non-Value").
    #[must_use]
    pub fn as_u64(&self) -> Option<u64> {
        let data_type = self.data_type();
        let bytes = self.encode_value();
        let is_number = matches!(data_type as u8, 0x08..=0x31 | 0xe0..=0xf0);
        if !is_number || data_type.is_signed() || bytes.len() > 8 {
            return None;
        }
        let has_non_value =
            data_type.is_unsigned() || matches!(data_type as u8, 0x10 | 0x30 | 0x31);
        if has_non_value && bytes.iter().all(|byte| *byte == 0xff) {
            return None;
        }
        Some(whole(&bytes, 0))
    }

    /// The number in a signed integer. `None` for other types, and for the
    /// value that means that there is none.
    #[must_use]
    pub fn as_i64(&self) -> Option<i64> {
        if !self.data_type().is_signed() {
            return None;
        }
        let bytes = self.encode_value();
        let (top, low) = bytes.split_last()?;
        if *top == 0x80 && low.iter().all(|byte| *byte == 0) {
            return None;
        }
        let fill = if top & 0x80 == 0 { 0 } else { 0xff };
        Some(i64::from_le_bytes(whole(&bytes, fill).to_le_bytes()))
    }

    /// The text of a character string.
    #[must_use]
    pub fn as_text(&self) -> Option<&str> {
        match self {
            Self::CharString(text) => Some(text),
            _ => None,
        }
    }

    /// Encode the value (data-type byte NOT included — callers prepend it).
    #[must_use]
    pub fn encode_value(&self) -> Vec<u8> {
        match self {
            Self::Boolean(b) => vec![u8::from(*b)],
            Self::Uint8(v) | Self::Enum8(v) => vec![*v],
            Self::Uint16(v) => v.to_le_bytes().to_vec(),
            Self::Uint32(v) => v.to_le_bytes().to_vec(),
            Self::Int8(v) => v.to_le_bytes().to_vec(),
            Self::Int16(v) => v.to_le_bytes().to_vec(),
            Self::CharString(s) => {
                let bytes = s.as_bytes();
                // 0xff would say that there is no text.
                let len = u8::try_from(bytes.len()).unwrap_or(u8::MAX).min(0xfe);
                let mut out = Vec::with_capacity(1 + bytes.len());
                out.push(len);
                out.extend_from_slice(&bytes[..usize::from(len)]);
                out
            }
            Self::Raw(_, bytes) => bytes.clone(),
        }
    }

    /// Decode a value of `dt` from `bytes`. Returns the value and the
    /// number of bytes consumed.
    ///
    /// # Errors
    /// Returns [`ZigbeeError::Truncated`] if `bytes` is too short.
    pub fn decode(dt: ZclDataType, bytes: &[u8]) -> Result<(Self, usize)> {
        let size = dt.measure(bytes, DEEPEST)?;
        let value = bytes.get(..size).ok_or(ZigbeeError::Truncated {
            need: size,
            have: bytes.len(),
        })?;
        let value = match (dt, value) {
            (ZclDataType::Boolean, [b @ (0 | 1)]) => Self::Boolean(*b == 1),
            (ZclDataType::Uint8, [v]) => Self::Uint8(*v),
            (ZclDataType::Enum8, [v]) => Self::Enum8(*v),
            (ZclDataType::Int8, [v]) => Self::Int8(i8::from_le_bytes([*v])),
            (ZclDataType::Uint16, [a, b]) => Self::Uint16(u16::from_le_bytes([*a, *b])),
            (ZclDataType::Int16, [a, b]) => Self::Int16(i16::from_le_bytes([*a, *b])),
            (ZclDataType::Uint32, [a, b, c, d]) => {
                Self::Uint32(u32::from_le_bytes([*a, *b, *c, *d]))
            }
            (ZclDataType::CharString, [count, text @ ..]) if *count != 0xff => {
                // Not every device sends UTF-8, and a name is worth having all
                // the same.
                Self::CharString(String::from_utf8_lossy(text).into_owned())
            }
            _ => Self::Raw(dt, value.to_vec()),
        };
        Ok((value, size))
    }
}

/// Up to eight bytes, the lowest first, and `fill` in the place of the rest.
fn whole(bytes: &[u8], fill: u8) -> u64 {
    let mut all = [fill; 8];
    for (place, byte) in all.iter_mut().zip(bytes) {
        *place = *byte;
    }
    u64::from_le_bytes(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn boolean_round_trip() -> TestResult {
        for b in [true, false] {
            let v = AttributeValue::Boolean(b);
            let bytes = v.encode_value();
            let (decoded, used) = AttributeValue::decode(ZclDataType::Boolean, &bytes)?;
            assert_eq!(decoded, v);
            assert_eq!(used, 1);
        }
        Ok(())
    }

    #[test]
    fn uint16_le_round_trip() -> TestResult {
        let v = AttributeValue::Uint16(0xbeef);
        let bytes = v.encode_value();
        assert_eq!(bytes, vec![0xef, 0xbe]);
        let (decoded, used) = AttributeValue::decode(ZclDataType::Uint16, &bytes)?;
        assert_eq!(decoded, v);
        assert_eq!(used, 2);
        Ok(())
    }

    #[test]
    fn int16_negative_round_trip() -> TestResult {
        let v = AttributeValue::Int16(-42);
        let bytes = v.encode_value();
        let (decoded, used) = AttributeValue::decode(ZclDataType::Int16, &bytes)?;
        assert_eq!(decoded, v);
        assert_eq!(used, 2);
        Ok(())
    }

    #[test]
    fn char_string_round_trip() -> TestResult {
        let v = AttributeValue::CharString("hello".into());
        let bytes = v.encode_value();
        assert_eq!(bytes, b"\x05hello");
        let (decoded, used) = AttributeValue::decode(ZclDataType::CharString, &bytes)?;
        assert_eq!(decoded, v);
        assert_eq!(used, 6);
        Ok(())
    }

    #[test]
    fn int8_is_one_twos_complement_byte() -> TestResult {
        for (value, byte) in [
            (0i8, 0x00u8),
            (1, 0x01),
            (i8::MAX, 0x7f),
            (-1, 0xff),
            (-42, 0xd6),
            (i8::MIN, 0x80),
        ] {
            let v = AttributeValue::Int8(value);
            assert_eq!(v.encode_value(), vec![byte]);
            let (decoded, used) = AttributeValue::decode(ZclDataType::Int8, &[byte])?;
            assert_eq!(decoded, v);
            assert_eq!(used, 1);
        }
        Ok(())
    }

    #[test]
    fn uint8_and_enum8_encode_as_their_single_byte() -> TestResult {
        for byte in [0x00u8, 0x01, 0x7f, 0x80, 0xff] {
            assert_eq!(AttributeValue::Uint8(byte).encode_value(), vec![byte]);
            assert_eq!(AttributeValue::Enum8(byte).encode_value(), vec![byte]);
            assert_eq!(
                AttributeValue::decode(ZclDataType::Uint8, &[byte])?,
                (AttributeValue::Uint8(byte), 1)
            );
            assert_eq!(
                AttributeValue::decode(ZclDataType::Enum8, &[byte])?,
                (AttributeValue::Enum8(byte), 1)
            );
        }
        Ok(())
    }

    #[test]
    fn char_string_decode_consumes_only_its_own_bytes() -> TestResult {
        // length 2, "ok", then bytes that belong to whatever follows
        let (decoded, used) = AttributeValue::decode(ZclDataType::CharString, b"\x02ok\xff\xff")?;
        assert_eq!(decoded, AttributeValue::CharString("ok".into()));
        assert_eq!(used, 3);
        // an empty string is just its length byte
        let (decoded, used) = AttributeValue::decode(ZclDataType::CharString, b"\x00rest")?;
        assert_eq!(decoded, AttributeValue::CharString(String::new()));
        assert_eq!(used, 1);
        // one byte short of the announced length
        let err = AttributeValue::decode(ZclDataType::CharString, b"\x03ok")
            .err()
            .ok_or("expected an error")?;
        assert!(matches!(err, ZigbeeError::Truncated { need: 4, have: 3 }));
        Ok(())
    }

    #[test]
    fn truncated_uint32_rejected() -> TestResult {
        let err = AttributeValue::decode(ZclDataType::Uint32, &[0x01, 0x02])
            .err()
            .ok_or("expected an error")?;
        assert!(matches!(err, ZigbeeError::Truncated { .. }));
        Ok(())
    }

    #[test]
    fn unknown_data_type_byte_rejected() -> TestResult {
        let err = ZclDataType::from_byte(0xab)
            .err()
            .ok_or("expected an error")?;
        assert!(matches!(err, ZigbeeError::Zcl(_)));
        Ok(())
    }
}
