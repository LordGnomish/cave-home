// SPDX-License-Identifier: Apache-2.0
// CLEAN-ROOM: Zigbee 3.0 spec + zigbee-herdsman API doc reference only; Z2M source NOT consulted
//! ZCL Foundation profile-wide commands — ZCL §2.4.
//!
//! Phase 1 implements:
//! - Read Attributes (0x00) — §2.4.1
//! - Read Attributes Response (0x01) — §2.4.2
//! - Write Attributes (0x02) — §2.4.3
//! - Write Attributes Response (0x04) — §2.4.5
//! - Configure Reporting (0x06) — §2.4.7
//! - Report Attributes (0x0a) — §2.4.11

use super::data_type::{AttributeValue, ZclDataType};
use crate::error::{Result, ZigbeeError};

/// Foundation command identifiers — ZCL §2.4 (Table 2-3).
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum FoundationCommandId {
    /// 0x00 — Read Attributes.
    ReadAttributes = 0x00,
    /// 0x01 — Read Attributes Response.
    ReadAttributesResponse = 0x01,
    /// 0x02 — Write Attributes.
    WriteAttributes = 0x02,
    /// 0x04 — Write Attributes Response.
    WriteAttributesResponse = 0x04,
    /// 0x06 — Configure Reporting.
    ConfigureReporting = 0x06,
    /// 0x0a — Report Attributes.
    ReportAttributes = 0x0a,
}

/// ZCL §2.4.1 Read Attributes payload.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReadAttributes {
    /// Attribute IDs the client wants.
    pub ids: Vec<u16>,
}

impl ReadAttributes {
    /// Encode as the ZCL frame payload.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.ids.len() * 2);
        for id in &self.ids {
            out.extend_from_slice(&id.to_le_bytes());
        }
        out
    }

    /// Decode the ZCL frame payload.
    ///
    /// # Errors
    /// Returns [`ZigbeeError::Truncated`] if the payload is not 2-byte aligned.
    pub fn decode(payload: &[u8]) -> Result<Self> {
        if payload.len() % 2 != 0 {
            return Err(ZigbeeError::Zcl(
                "Read Attributes payload not 2-byte aligned".into(),
            ));
        }
        let ids = payload
            .chunks_exact(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        Ok(Self { ids })
    }
}

/// One record inside a Read Attributes Response — ZCL §2.4.2.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AttributeRecord {
    /// Attribute ID.
    pub id: u16,
    /// 0x00 ⇒ success (value follows); non-zero ⇒ ZCL status, no value.
    pub status: u8,
    /// Value (only meaningful when `status == 0`).
    pub value: Option<AttributeValue>,
}

/// ZCL §2.4.2 Read Attributes Response payload.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReadAttributesResponse {
    /// Per-attribute records.
    pub records: Vec<AttributeRecord>,
}

impl ReadAttributesResponse {
    /// Encode as the ZCL frame payload.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for r in &self.records {
            out.extend_from_slice(&r.id.to_le_bytes());
            out.push(r.status);
            if r.status == 0x00 {
                if let Some(v) = &r.value {
                    out.push(v.data_type() as u8);
                    out.extend_from_slice(&v.encode_value());
                }
            }
        }
        out
    }

    /// Decode the ZCL frame payload.
    ///
    /// # Errors
    /// Returns [`ZigbeeError::Truncated`] or [`ZigbeeError::Zcl`].
    pub fn decode(payload: &[u8]) -> Result<Self> {
        let mut i = 0;
        let mut records = Vec::new();
        while i < payload.len() {
            if payload.len() < i + 3 {
                return Err(ZigbeeError::Truncated {
                    need: i + 3,
                    have: payload.len(),
                });
            }
            let id = u16::from_le_bytes([payload[i], payload[i + 1]]);
            let status = payload[i + 2];
            i += 3;
            let value = if status == 0x00 {
                if i >= payload.len() {
                    return Err(ZigbeeError::Truncated {
                        need: i + 1,
                        have: payload.len(),
                    });
                }
                let dt = ZclDataType::from_byte(payload[i])?;
                i += 1;
                let (v, used) = AttributeValue::decode(dt, &payload[i..])?;
                i += used;
                Some(v)
            } else {
                None
            };
            records.push(AttributeRecord { id, status, value });
        }
        Ok(Self { records })
    }
}

/// ZCL §2.4.3 Write Attributes payload.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WriteAttributes {
    /// (Attribute ID, value) tuples.
    pub writes: Vec<(u16, AttributeValue)>,
}

impl WriteAttributes {
    /// Encode as the ZCL frame payload.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        for (id, v) in &self.writes {
            out.extend_from_slice(&id.to_le_bytes());
            out.push(v.data_type() as u8);
            out.extend_from_slice(&v.encode_value());
        }
        out
    }

    /// Decode the ZCL frame payload.
    ///
    /// # Errors
    /// Returns [`ZigbeeError::Truncated`] or [`ZigbeeError::Zcl`].
    pub fn decode(payload: &[u8]) -> Result<Self> {
        let mut i = 0;
        let mut writes = Vec::new();
        while i < payload.len() {
            if payload.len() < i + 3 {
                return Err(ZigbeeError::Truncated {
                    need: i + 3,
                    have: payload.len(),
                });
            }
            let id = u16::from_le_bytes([payload[i], payload[i + 1]]);
            let dt = ZclDataType::from_byte(payload[i + 2])?;
            i += 3;
            let (v, used) = AttributeValue::decode(dt, &payload[i..])?;
            i += used;
            writes.push((id, v));
        }
        Ok(Self { writes })
    }
}

/// Reporting direction — ZCL §2.4.7.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[repr(u8)]
pub enum ReportingDirection {
    /// 0x00 — the device reports to its bound peer.
    Reported = 0x00,
    /// 0x01 — the device expects to receive reports for the attribute.
    Received = 0x01,
}

/// One record of a Configure Reporting command — ZCL revision 8, 2.5.7.1.
///
/// It is for an attribute that the device is to report. A record for the other
/// direction has only a timeout, and nothing here sends or expects one.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ConfigureReporting {
    /// Direction byte.
    pub direction: ReportingDirection,
    /// Attribute id.
    pub attribute_id: u16,
    /// Attribute data type (only for `Reported`).
    pub data_type: ZclDataType,
    /// Minimum reporting interval (seconds).
    pub min_interval: u16,
    /// Maximum reporting interval (seconds).
    pub max_interval: u16,
    /// How much an analog attribute has to change to be reported (2.5.7.1.7).
    /// A discrete one has none.
    pub reportable_change: Option<AttributeValue>,
}

impl ConfigureReporting {
    /// Encode this single record.
    #[must_use]
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(10);
        out.push(self.direction as u8);
        out.extend_from_slice(&self.attribute_id.to_le_bytes());
        out.push(self.data_type as u8);
        out.extend_from_slice(&self.min_interval.to_le_bytes());
        out.extend_from_slice(&self.max_interval.to_le_bytes());
        if let Some(change) = &self.reportable_change {
            out.extend_from_slice(&change.encode_value());
        }
        out
    }

    /// Decode a single record from the head of `payload`.
    ///
    /// # Errors
    /// Returns [`ZigbeeError::Truncated`] if `payload` is too short, and
    /// [`ZigbeeError::Zcl`] for a record of the other direction.
    pub fn decode(payload: &[u8]) -> Result<(Self, usize)> {
        if payload.len() < 8 {
            return Err(ZigbeeError::Truncated {
                need: 8,
                have: payload.len(),
            });
        }
        if payload[0] != ReportingDirection::Reported as u8 {
            return Err(ZigbeeError::Zcl(format!(
                "reporting direction 0x{:02x} has no such record",
                payload[0]
            )));
        }
        let data_type = ZclDataType::from_byte(payload[3])?;
        let mut used = 8;
        let reportable_change = if data_type.is_analog() {
            let (change, size) = AttributeValue::decode(data_type, &payload[used..])?;
            used += size;
            Some(change)
        } else {
            None
        };
        Ok((
            Self {
                direction: ReportingDirection::Reported,
                attribute_id: u16::from_le_bytes([payload[1], payload[2]]),
                data_type,
                min_interval: u16::from_le_bytes([payload[4], payload[5]]),
                max_interval: u16::from_le_bytes([payload[6], payload[7]]),
                reportable_change,
            },
            used,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn read_attributes_round_trip() -> TestResult {
        let r = ReadAttributes {
            ids: vec![0x0000, 0x0004, 0x0005],
        };
        let bytes = r.encode();
        assert_eq!(bytes, vec![0x00, 0x00, 0x04, 0x00, 0x05, 0x00]);
        let decoded = ReadAttributes::decode(&bytes)?;
        assert_eq!(decoded, r);
        Ok(())
    }

    #[test]
    fn read_attributes_decode_rejects_odd_length() {
        assert!(matches!(
            ReadAttributes::decode(&[0x01]),
            Err(ZigbeeError::Zcl(_))
        ));
    }

    #[test]
    fn read_attributes_response_success_record_round_trip() -> TestResult {
        let resp = ReadAttributesResponse {
            records: vec![
                AttributeRecord {
                    id: 0x0000,
                    status: 0x00,
                    value: Some(AttributeValue::Uint8(7)),
                },
                AttributeRecord {
                    id: 0x0001,
                    status: 0x86, // UNSUPPORTED_ATTRIBUTE
                    value: None,
                },
            ],
        };
        let bytes = resp.encode();
        let decoded = ReadAttributesResponse::decode(&bytes)?;
        assert_eq!(decoded, resp);
        Ok(())
    }

    #[test]
    fn write_attributes_round_trip() -> TestResult {
        let w = WriteAttributes {
            writes: vec![
                (0x0000, AttributeValue::Boolean(true)),
                (0x0010, AttributeValue::Uint16(0xabcd)),
                (0x0020, AttributeValue::CharString("ok".into())),
            ],
        };
        let bytes = w.encode();
        let decoded = WriteAttributes::decode(&bytes)?;
        assert_eq!(decoded, w);
        Ok(())
    }

    #[test]
    fn configure_reporting_round_trip() -> TestResult {
        let c = ConfigureReporting {
            direction: ReportingDirection::Reported,
            attribute_id: 0x0021,
            data_type: ZclDataType::Uint8,
            min_interval: 1,
            max_interval: 60,
            reportable_change: Some(AttributeValue::Uint8(2)),
        };
        let bytes = c.encode();
        // With the reportable change of an analog type (2.5.7.1.7).
        assert_eq!(bytes.len(), 9);
        let (decoded, used) = ConfigureReporting::decode(&bytes)?;
        assert_eq!(decoded, c);
        assert_eq!(used, 9);
        Ok(())
    }
}
