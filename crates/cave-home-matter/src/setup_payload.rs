// SPDX-License-Identifier: Apache-2.0
// Portions of connectedhomeip (Apache-2.0): copyright 2020-2024 Project CHIP Authors, 2013-2018 Nest Labs, Inc., 2019 Google LLC
//! Matter onboarding payload — QR code + manual pairing code parser.
//!
//! # Upstream: project-chip/connectedhomeip@5bb5c9e2:src/setup_payload/
//!
//! Hand-port of:
//! - `SetupPayload.cpp` / `SetupPayload.h`
//! - `QRCodeSetupPayloadParser.cpp`
//! - `ManualSetupPayloadParser.cpp`
//! - `Base38.cpp` (Verhoeff helper in `ManualSetupPayloadParser.cpp`)
//!
//! ## Grandma-friendly UX note (Charter §6.3, ADR-007)
//! Users never see "discriminator" / "passcode" / "VID/PID" in the UI:
//! - Portal **"Matter cihazı ekle"** scans QR via the phone camera.
//! - cavectl **`matter pair --code <QR or 11/21-digit>`** accepts either
//!   form and routes it through this parser.

use crate::error::{MatterError, Result};
use crate::num::{low_u8, low_u16};
use std::fmt;

/// Reserved chip well-known QR prefix.
///
/// # Upstream: `src/setup_payload/SetupPayload.h::kQRCodePrefix`
pub const QR_CODE_PREFIX: &str = "MT:";

/// Maximum supported version-byte value (3 bits).
///
/// # Upstream: `src/setup_payload/SetupPayload.h::kTotalPayloadDataSizeInBits`
pub const VERSION_MAX: u8 = 0b111;

/// VID/PID/Discriminator/Passcode field widths in the QR payload.
///
/// # Upstream: `src/setup_payload/SetupPayload.h`
const VERSION_FIELD_BITS: u8 = 3;
const VENDOR_ID_FIELD_BITS: u8 = 16;
const PRODUCT_ID_FIELD_BITS: u8 = 16;
const COMMISSIONING_FLOW_FIELD_BITS: u8 = 2;
const RENDEZVOUS_INFO_FIELD_BITS: u8 = 8;
const DISCRIMINATOR_FIELD_BITS: u8 = 12;
const PASSCODE_FIELD_BITS: u8 = 27;
const PADDING_FIELD_BITS: u8 = 4;

/// Total fixed payload size (bits).
///
/// # Upstream: `src/setup_payload/SetupPayload.h::kTotalPayloadDataSizeInBits`
pub const TOTAL_PAYLOAD_DATA_SIZE_BITS: usize = (VERSION_FIELD_BITS
    + VENDOR_ID_FIELD_BITS
    + PRODUCT_ID_FIELD_BITS
    + COMMISSIONING_FLOW_FIELD_BITS
    + RENDEZVOUS_INFO_FIELD_BITS
    + DISCRIMINATOR_FIELD_BITS
    + PASSCODE_FIELD_BITS
    + PADDING_FIELD_BITS) as usize;

/// `CommissioningFlow` enum.
///
/// # Upstream: `src/setup_payload/SetupPayload.h::CommissioningFlow`
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CommissioningFlow {
    /// 0 — standard commissioning flow.
    Standard,
    /// 1 — user interaction (button press) needed before commissioning.
    UserActionRequired,
    /// 2 — custom flow (manufacturer-provided URL).
    Custom,
}

impl CommissioningFlow {
    fn from_bits(b: u8) -> Result<Self> {
        match b {
            0 => Ok(Self::Standard),
            1 => Ok(Self::UserActionRequired),
            2 => Ok(Self::Custom),
            other => Err(MatterError::SetupPayloadParse(format!(
                "unknown commissioning flow {other}"
            ))),
        }
    }
}

/// Rendezvous (discovery) information bits.
///
/// # Upstream: `src/setup_payload/SetupPayload.h::RendezvousInformationFlag`
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct RendezvousInformationFlags(pub u8);

impl RendezvousInformationFlags {
    pub const NONE: u8 = 0x00;
    pub const SOFT_AP: u8 = 1 << 0;
    pub const BLE: u8 = 1 << 1;
    pub const ON_NETWORK: u8 = 1 << 2;
    pub const WIFI_PAF: u8 = 1 << 3;
    pub const NFC: u8 = 1 << 4;

    #[must_use]
    pub const fn has(self, flag: u8) -> bool {
        self.0 & flag == flag
    }
}

/// Fully-parsed setup payload.
///
/// # Upstream: `src/setup_payload/SetupPayload.h::SetupPayload`
#[derive(Clone, Eq, PartialEq)]
pub struct SetupPayload {
    pub version: u8,
    pub vendor_id: u16,
    pub product_id: u16,
    pub commissioning_flow: CommissioningFlow,
    pub rendezvous_information: RendezvousInformationFlags,
    pub discriminator: u16,
    pub passcode: u32,
}

/// It does not show the passcode.
impl fmt::Debug for SetupPayload {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SetupPayload")
            .field("vendor_id", &self.vendor_id)
            .field("product_id", &self.product_id)
            .field("discriminator", &self.discriminator)
            .finish_non_exhaustive()
    }
}

impl SetupPayload {
    /// Reject payloads that violate the spec's range rules.
    ///
    /// # Upstream: `src/setup_payload/SetupPayload.cpp::SetupPayload::isValidQRCodePayload`
    ///
    /// # Errors
    /// [`MatterError::SetupPayloadParse`] if the version exceeds
    /// [`VERSION_MAX`], the discriminator does not fit 12 bits, or the passcode
    /// is 0, above 99999998 or one of the trivial values the spec forbids.
    pub fn validate(&self) -> Result<()> {
        const FORBIDDEN: &[u32] = &[
            11_111_111, 22_222_222, 33_333_333, 44_444_444, 55_555_555, 66_666_666, 77_777_777,
            88_888_888, 12_345_678, 87_654_321,
        ];
        if self.version > VERSION_MAX {
            return Err(MatterError::SetupPayloadParse(format!(
                "version {} > {}",
                self.version, VERSION_MAX
            )));
        }
        if self.discriminator > 0x0FFF {
            return Err(MatterError::SetupPayloadParse(
                "discriminator out of range".into(),
            ));
        }
        // 27-bit passcode; reject the trivial/forbidden values per spec.
        if self.passcode == 0 || self.passcode > 0x05F5_E0FE {
            return Err(MatterError::SetupPayloadParse(
                "passcode 0 or > 99999998 is forbidden by the spec".into(),
            ));
        }
        if FORBIDDEN.contains(&self.passcode) {
            return Err(MatterError::SetupPayloadParse(
                "trivial / forbidden passcode".into(),
            ));
        }
        Ok(())
    }
}

// -----------------------------------------------------------------------------
// Base38 — used by the QR encoding.
// # Upstream: src/setup_payload/Base38.cpp
// -----------------------------------------------------------------------------

const BASE38_ALPHABET: &[u8] = b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ-.";

/// Decode a base-38 chip QR payload back into bytes.
///
/// # Upstream: `src/setup_payload/Base38.cpp::Base38Decode`
///
/// # Errors
/// [`MatterError::SetupPayloadParse`] if `input` holds a character outside
/// the Base38 alphabet or ends in a chunk of 1 or 3 characters.
pub fn base38_decode(input: &str) -> Result<Vec<u8>> {
    // The chip encoding packs runs of 5 chars -> 3 bytes, 4 chars -> 2 bytes,
    // 2 chars -> 1 byte. Decode in those run lengths.
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(input.len() * 3 / 5 + 1);
    let mut i = 0;
    while i < bytes.len() {
        let remaining = bytes.len() - i;
        let (chunk, decoded_bytes) = match remaining {
            r if r >= 5 => (5usize, 3usize),
            4 => (4, 2),
            2 => (2, 1),
            _ => {
                return Err(MatterError::SetupPayloadParse(format!(
                    "base38: invalid trailing chunk of {remaining} char(s)"
                )));
            }
        };
        let mut value: u32 = 0;
        for j in (0..chunk).rev() {
            let c = bytes[i + j];
            // The character's position in the alphabet, counted as a `u32`.
            let idx = (0u32..)
                .zip(BASE38_ALPHABET)
                .find_map(|(index, &a)| (a == c).then_some(index))
                .ok_or_else(|| {
                    MatterError::SetupPayloadParse(format!("base38: invalid char {:?}", c as char))
                })?;
            value = value * 38 + idx;
        }
        for k in 0..decoded_bytes {
            out.push(((value >> (8 * k)) & 0xff) as u8);
        }
        i += chunk;
    }
    Ok(out)
}

/// Encode bytes -> chip-flavoured Base38.
///
/// # Upstream: `src/setup_payload/Base38.cpp::Base38Encode`
#[must_use]
pub fn base38_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len() * 5 / 3 + 1);
    let mut i = 0;
    while i < input.len() {
        let remaining = input.len() - i;
        let (chunk, encoded_chars) = match remaining {
            r if r >= 3 => (3usize, 5usize),
            2 => (2, 4),
            1 => (1, 2),
            _ => unreachable!(),
        };
        let mut value: u32 = 0;
        for j in (0..chunk).rev() {
            value = (value << 8) | u32::from(input[i + j]);
        }
        for _ in 0..encoded_chars {
            out.push(BASE38_ALPHABET[(value % 38) as usize] as char);
            value /= 38;
        }
        i += chunk;
    }
    out
}

// -----------------------------------------------------------------------------
// QR code parser.
// # Upstream: src/setup_payload/QRCodeSetupPayloadParser.cpp
// -----------------------------------------------------------------------------

/// Decode the QR `MT:....` form into a [`SetupPayload`].
///
/// # Upstream: `src/setup_payload/QRCodeSetupPayloadParser.cpp::QRCodeSetupPayloadParser::populatePayload`
///
/// # Errors
/// [`MatterError::SetupPayloadParse`] if the `MT:` prefix is missing, the
/// body is not Base38 or is shorter than the fixed payload, the
/// commissioning flow is unknown, or the payload fails
/// [`SetupPayload::validate`].
pub fn parse_qr_payload(qr: &str) -> Result<SetupPayload> {
    let body = qr
        .strip_prefix(QR_CODE_PREFIX)
        .ok_or_else(|| MatterError::SetupPayloadParse("missing 'MT:' prefix".into()))?;
    let bytes = base38_decode(body)?;
    if bytes.len() * 8 < TOTAL_PAYLOAD_DATA_SIZE_BITS {
        return Err(MatterError::SetupPayloadParse(format!(
            "decoded {} bits, expected at least {}",
            bytes.len() * 8,
            TOTAL_PAYLOAD_DATA_SIZE_BITS
        )));
    }
    let mut reader = BitReader::new(&bytes);
    let version = low_u8(reader.read(VERSION_FIELD_BITS));
    let vendor_id = low_u16(reader.read(VENDOR_ID_FIELD_BITS));
    let product_id = low_u16(reader.read(PRODUCT_ID_FIELD_BITS));
    let flow_bits = low_u8(reader.read(COMMISSIONING_FLOW_FIELD_BITS));
    let rendezvous = low_u8(reader.read(RENDEZVOUS_INFO_FIELD_BITS));
    let discriminator = low_u16(reader.read(DISCRIMINATOR_FIELD_BITS));
    let passcode = reader.read(PASSCODE_FIELD_BITS);

    let payload = SetupPayload {
        version,
        vendor_id,
        product_id,
        commissioning_flow: CommissioningFlow::from_bits(flow_bits)?,
        rendezvous_information: RendezvousInformationFlags(rendezvous),
        discriminator,
        passcode,
    };
    payload.validate()?;
    Ok(payload)
}

/// Encode a payload back to the QR string form. Test convenience.
///
/// # Upstream: `src/setup_payload/QRCodeSetupPayloadGenerator.cpp::payloadBase38Representation`
///
/// # Errors
/// Whatever [`SetupPayload::validate`] reports.
pub fn encode_qr_payload(p: &SetupPayload) -> Result<String> {
    p.validate()?;
    let mut writer = BitWriter::new();
    writer.write(u32::from(p.version), VERSION_FIELD_BITS);
    writer.write(u32::from(p.vendor_id), VENDOR_ID_FIELD_BITS);
    writer.write(u32::from(p.product_id), PRODUCT_ID_FIELD_BITS);
    writer.write(
        match p.commissioning_flow {
            CommissioningFlow::Standard => 0,
            CommissioningFlow::UserActionRequired => 1,
            CommissioningFlow::Custom => 2,
        },
        COMMISSIONING_FLOW_FIELD_BITS,
    );
    writer.write(
        u32::from(p.rendezvous_information.0),
        RENDEZVOUS_INFO_FIELD_BITS,
    );
    writer.write(u32::from(p.discriminator), DISCRIMINATOR_FIELD_BITS);
    writer.write(p.passcode, PASSCODE_FIELD_BITS);
    writer.write(0, PADDING_FIELD_BITS);
    let body = base38_encode(&writer.into_bytes());
    Ok(format!("{QR_CODE_PREFIX}{body}"))
}

// -----------------------------------------------------------------------------
// Manual pairing code parser.
// # Upstream: src/setup_payload/ManualSetupPayloadParser.cpp
// -----------------------------------------------------------------------------

/// Short manual pairing code length (no VID/PID).
const MANUAL_SHORT_LEN: usize = 11;
/// Long manual pairing code length (with VID/PID).
const MANUAL_LONG_LEN: usize = 21;

/// Parse the chip 11-or-21-digit manual pairing code.
///
/// Short form, 11 digits:
///   - 1 digit  : the first 2 bits of the discriminator, and whether maker and
///     product follow
///   - 5 digits : 2 more bits of the discriminator, the last 14 bits of the
///     passcode
///   - 4 digits : the first 13 bits of the passcode
///   - 1 digit  : Verhoeff check
///
/// Long (21 digits) appends VID + PID (5 digits each, padded leading zeros).
///
/// # Upstream: `src/setup_payload/ManualSetupPayloadParser.cpp::ManualSetupPayloadParser::populatePayload`
///
/// # Errors
/// [`MatterError::SetupPayloadParse`] if `code` is not 11 or 21 ASCII
/// digits, its Verhoeff check digit is wrong, its first digit does not fit its
/// length, the vendor or product id does
/// not fit 16 bits, or the payload fails [`SetupPayload::validate`].
pub fn parse_manual_pairing_code(code: &str) -> Result<SetupPayload> {
    if !code.chars().all(|c| c.is_ascii_digit()) {
        return Err(MatterError::SetupPayloadParse(
            "manual code must be ASCII digits".into(),
        ));
    }
    if code.len() != MANUAL_SHORT_LEN && code.len() != MANUAL_LONG_LEN {
        return Err(MatterError::SetupPayloadParse(format!(
            "manual code must be 11 or 21 digits, got {}",
            code.len()
        )));
    }

    // Verhoeff check digit.
    let (body, check_str) = code.split_at(code.len() - 1);
    let provided_check: u8 = check_str.parse().map_err(|_| {
        MatterError::SetupPayloadParse("non-digit in Verhoeff check position".into())
    })?;
    let expected_check = verhoeff_compute_check(body);
    if provided_check != expected_check {
        return Err(MatterError::SetupPayloadParse(format!(
            "Verhoeff check failed: expected {expected_check}, got {provided_check}"
        )));
    }

    // Parse digit-groups.
    let d1: u32 = body[0..1]
        .parse()
        .map_err(|_| MatterError::SetupPayloadParse("bad d1 chunk".into()))?;
    let d2: u32 = body[1..6]
        .parse()
        .map_err(|_| MatterError::SetupPayloadParse("bad d2 chunk".into()))?;
    let d3: u32 = body[6..10]
        .parse()
        .map_err(|_| MatterError::SetupPayloadParse("bad d3 chunk".into()))?;

    // 5.1.4.1 of the specification: the first digit holds the first
    // two bits of the discriminator, and 4 more if maker and product follow.
    let is_long = code.len() == MANUAL_LONG_LEN;
    if d1 > 7 || (d1 & 0x4 != 0) != is_long {
        return Err(MatterError::SetupPayloadParse(
            "the first digit does not fit the length".into(),
        ));
    }
    // The next five hold two more of them and the last 14 bits of the
    // passcode, and four digits its first 13 bits.
    let discriminator = low_u16(((d1 & 0x3) << 2) | ((d2 >> 14) & 0x3));
    let passcode = (d3 << 14) | (d2 & 0x3FFF);

    let (vendor_id, product_id) = if is_long {
        let vid: u16 = body[10..15]
            .parse()
            .map_err(|_| MatterError::SetupPayloadParse("bad VID chunk".into()))?;
        let pid: u16 = body[15..20]
            .parse()
            .map_err(|_| MatterError::SetupPayloadParse("bad PID chunk".into()))?;
        (vid, pid)
    } else {
        (0, 0)
    };

    let payload = SetupPayload {
        version: 0,
        vendor_id,
        product_id,
        commissioning_flow: CommissioningFlow::Standard,
        rendezvous_information: RendezvousInformationFlags(RendezvousInformationFlags::BLE),
        discriminator, // the first 4 of its 12 bits
        passcode,
    };
    payload.validate()?;
    Ok(payload)
}

// -----------------------------------------------------------------------------
// Verhoeff check digit.
// # Upstream: src/setup_payload/Verhoeff.cpp
// -----------------------------------------------------------------------------

const VERHOEFF_D: [[u8; 10]; 10] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
    [1, 2, 3, 4, 0, 6, 7, 8, 9, 5],
    [2, 3, 4, 0, 1, 7, 8, 9, 5, 6],
    [3, 4, 0, 1, 2, 8, 9, 5, 6, 7],
    [4, 0, 1, 2, 3, 9, 5, 6, 7, 8],
    [5, 9, 8, 7, 6, 0, 4, 3, 2, 1],
    [6, 5, 9, 8, 7, 1, 0, 4, 3, 2],
    [7, 6, 5, 9, 8, 2, 1, 0, 4, 3],
    [8, 7, 6, 5, 9, 3, 2, 1, 0, 4],
    [9, 8, 7, 6, 5, 4, 3, 2, 1, 0],
];
const VERHOEFF_P: [[u8; 10]; 8] = [
    [0, 1, 2, 3, 4, 5, 6, 7, 8, 9],
    [1, 5, 7, 6, 2, 8, 3, 0, 9, 4],
    [5, 8, 0, 3, 7, 9, 6, 1, 4, 2],
    [8, 9, 1, 6, 0, 4, 3, 5, 2, 7],
    [9, 4, 5, 3, 1, 2, 6, 8, 7, 0],
    [4, 2, 8, 6, 5, 7, 3, 9, 0, 1],
    [2, 7, 9, 3, 8, 0, 6, 4, 1, 5],
    [7, 0, 4, 6, 9, 1, 3, 2, 5, 8],
];
const VERHOEFF_INV: [u8; 10] = [0, 4, 3, 2, 1, 5, 6, 7, 8, 9];

/// Verhoeff check digit over a digit-only ASCII string.
///
/// # Upstream: `src/setup_payload/Verhoeff.cpp::ComputeCheckChar`
#[must_use]
pub fn verhoeff_compute_check(s: &str) -> u8 {
    let mut c = 0u8;
    let digits: Vec<u8> = s.bytes().map(|b| b - b'0').rev().collect();
    for (i, &d) in digits.iter().enumerate() {
        let p_row = (i + 1) % 8;
        let permuted = VERHOEFF_P[p_row][d as usize];
        c = VERHOEFF_D[c as usize][permuted as usize];
    }
    VERHOEFF_INV[c as usize]
}

// -----------------------------------------------------------------------------
// Bit reader / writer helpers.
// -----------------------------------------------------------------------------

struct BitReader<'a> {
    bytes: &'a [u8],
    bit_pos: usize,
}

impl<'a> BitReader<'a> {
    const fn new(bytes: &'a [u8]) -> Self {
        Self { bytes, bit_pos: 0 }
    }
    fn read(&mut self, width: u8) -> u32 {
        let mut v: u32 = 0;
        for i in 0..width {
            let byte = self.bit_pos / 8;
            let bit_in_byte = self.bit_pos % 8;
            let bit = (self.bytes[byte] >> bit_in_byte) & 0x1;
            v |= u32::from(bit) << i;
            self.bit_pos += 1;
        }
        v
    }
}

struct BitWriter {
    bytes: Vec<u8>,
    bit_pos: usize,
}

impl BitWriter {
    const fn new() -> Self {
        Self {
            bytes: Vec::new(),
            bit_pos: 0,
        }
    }
    fn write(&mut self, value: u32, width: u8) {
        for i in 0..width {
            let bit = ((value >> i) & 0x1) as u8;
            let byte = self.bit_pos / 8;
            if byte >= self.bytes.len() {
                self.bytes.push(0);
            }
            let bit_in_byte = self.bit_pos % 8;
            self.bytes[byte] |= bit << bit_in_byte;
            self.bit_pos += 1;
        }
    }
    fn into_bytes(self) -> Vec<u8> {
        self.bytes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;

    /// # Upstream: `src/setup_payload/tests/TestQRCodeSetupPayload.cpp::TestPayloadRoundtrip`
    #[test]
    fn qr_payload_round_trip() -> TestResult {
        let original = SetupPayload {
            version: 0,
            vendor_id: 0xFFF1,
            product_id: 0x8001,
            commissioning_flow: CommissioningFlow::Standard,
            rendezvous_information: RendezvousInformationFlags(RendezvousInformationFlags::BLE),
            discriminator: 0xF00,
            passcode: 20_202_021,
        };
        let qr = encode_qr_payload(&original)?;
        assert!(qr.starts_with(QR_CODE_PREFIX));
        let parsed = parse_qr_payload(&qr)?;
        assert_eq!(parsed, original);
        Ok(())
    }

    /// # Upstream: `src/setup_payload/tests/TestQRCodeSetupPayload.cpp::TestPayloadParseFromQR`
    #[test]
    fn parses_minimal_qr_payload() -> TestResult {
        let payload = SetupPayload {
            version: 0,
            vendor_id: 0x1234,
            product_id: 0x5678,
            commissioning_flow: CommissioningFlow::Standard,
            rendezvous_information: RendezvousInformationFlags(
                RendezvousInformationFlags::BLE | RendezvousInformationFlags::ON_NETWORK,
            ),
            discriminator: 0xABC,
            passcode: 12_345_679,
        };
        let qr = encode_qr_payload(&payload)?;
        let parsed = parse_qr_payload(&qr)?;
        assert_eq!(parsed.vendor_id, 0x1234);
        assert_eq!(parsed.product_id, 0x5678);
        assert_eq!(parsed.discriminator, 0xABC);
        assert_eq!(parsed.passcode, 12_345_679);
        assert!(
            parsed
                .rendezvous_information
                .has(RendezvousInformationFlags::BLE)
        );
        assert!(
            parsed
                .rendezvous_information
                .has(RendezvousInformationFlags::ON_NETWORK)
        );
        Ok(())
    }

    #[test]
    fn rejects_qr_without_mt_prefix() -> TestResult {
        let Err(err) = parse_qr_payload("XX:ABCDEFGH") else {
            return Err("must fail".into());
        };
        let MatterError::SetupPayloadParse(msg) = err else {
            return Err(format!("unexpected error: {err:?}").into());
        };
        assert!(msg.contains("prefix"));
        Ok(())
    }

    /// # Upstream: `src/setup_payload/tests/TestBase38.cpp::TestBase38_EncodeDecode`
    #[test]
    fn base38_round_trip() -> TestResult {
        for input in [
            &b"hello"[..],
            &b"\x00\x01\x02\x03"[..],
            &b"\xff\xff\xff"[..],
            &b"!"[..],
        ] {
            let encoded = base38_encode(input);
            let decoded = base38_decode(&encoded)?;
            assert_eq!(decoded, input, "encode/decode mismatch for {input:?}");
        }
        Ok(())
    }

    /// # Upstream: `src/setup_payload/tests/TestVerhoeff.cpp::TestVerhoeff`
    #[test]
    fn verhoeff_known_vectors() {
        // The Verhoeff algorithm: appending the check digit must yield a
        // string whose Verhoeff sum is zero.
        // Independent known vector: ComputeCheckChar("236") = 3 (Verhoeff classic).
        assert_eq!(verhoeff_compute_check("236"), 3);

        // Round-trip property: appending the computed check digit produces a
        // valid Verhoeff sequence (inverse check digit == 0).
        for s in ["1", "12345", "9876543210", "0000000000"] {
            let check = verhoeff_compute_check(s);
            let full = format!("{s}{check}");
            // The full sequence's "check" should be 0 (Verhoeff terminates on inv 0).
            let mut c: u8 = 0;
            for (i, b) in full.bytes().rev().enumerate() {
                let d = b - b'0';
                let p_row = i % 8;
                let permuted = VERHOEFF_P[p_row][d as usize];
                c = VERHOEFF_D[c as usize][permuted as usize];
            }
            assert_eq!(c, 0, "verhoeff sum non-zero for {full}");
        }
    }

    /// # Upstream: `src/setup_payload/tests/TestManualCode.cpp::TestPayloadParser_ShortRepresentation`
    #[test]
    fn parses_manual_pairing_code_short() -> TestResult {
        // Construct an 11-digit short manual code synthetically:
        //   discriminator = 0b1010 (only 4 bits in the manual short form),
        //   passcode      = 20202021.
        let body = encode_manual_short(0b1010, 20_202_021);
        let check = verhoeff_compute_check(&body);
        let code = format!("{body}{check}");
        assert_eq!(code.len(), MANUAL_SHORT_LEN);
        let parsed = parse_manual_pairing_code(&code)?;
        assert_eq!(parsed.discriminator, 0b1010);
        assert_eq!(parsed.passcode, 20_202_021);
        assert_eq!(parsed.vendor_id, 0);
        assert_eq!(parsed.product_id, 0);
        Ok(())
    }

    /// # Upstream: `src/setup_payload/tests/TestManualCode.cpp::TestPayloadParser_LongRepresentation`
    #[test]
    fn parses_manual_pairing_code_long() -> TestResult {
        let body_short = encode_manual_short(0b0011, 12_345_679);
        // The first digit of a long code is 4 more.
        let body = format!("4{}{:05}{:05}", &body_short[1..], 0xFFF1u16, 0x8001u16);
        let check = verhoeff_compute_check(&body);
        let code = format!("{body}{check}");
        assert_eq!(code.len(), MANUAL_LONG_LEN);
        let parsed = parse_manual_pairing_code(&code)?;
        assert_eq!(parsed.discriminator, 0b0011);
        assert_eq!(parsed.passcode, 12_345_679);
        assert_eq!(parsed.vendor_id, 0xFFF1);
        assert_eq!(parsed.product_id, 0x8001);
        Ok(())
    }

    #[test]
    fn manual_rejects_bad_verhoeff() -> TestResult {
        let body = encode_manual_short(0b0001, 11_111_119);
        let bad_check = (verhoeff_compute_check(&body) + 1) % 10;
        let code = format!("{body}{bad_check}");
        let Err(err) = parse_manual_pairing_code(&code) else {
            return Err("bad checksum must fail".into());
        };
        let MatterError::SetupPayloadParse(msg) = err else {
            return Err(format!("unexpected error {err:?}").into());
        };
        assert!(msg.contains("Verhoeff"));
        Ok(())
    }

    #[test]
    fn manual_rejects_wrong_length() -> TestResult {
        let Err(err) = parse_manual_pairing_code("12345") else {
            return Err("must fail".into());
        };
        let MatterError::SetupPayloadParse(msg) = err else {
            return Err(format!("unexpected error {err:?}").into());
        };
        assert!(msg.contains("11 or 21"));
        Ok(())
    }

    #[test]
    fn validate_rejects_trivial_passcodes() {
        let p = SetupPayload {
            version: 0,
            vendor_id: 0,
            product_id: 0,
            commissioning_flow: CommissioningFlow::Standard,
            rendezvous_information: RendezvousInformationFlags(RendezvousInformationFlags::BLE),
            discriminator: 1,
            passcode: 11_111_111,
        };
        assert!(p.validate().is_err());
    }

    // Test helper — mirror of the encoder used in
    // src/setup_payload/ManualSetupPayloadGenerator.cpp.
    fn encode_manual_short(discriminator_4: u16, passcode_27: u32) -> String {
        let d1 = u32::from(discriminator_4 >> 2);
        let d2 = (u32::from(discriminator_4 & 0x3) << 14) | (passcode_27 & 0x3FFF);
        let d3 = passcode_27 >> 14;
        format!("{d1:01}{d2:05}{d3:04}")
    }

    // --- Pinning tests: literal bytes, parsed values and error texts ---------

    fn sample_payload(
        version: u8,
        vendor_id: u16,
        product_id: u16,
        flow: CommissioningFlow,
        rendezvous: u8,
        discriminator: u16,
        passcode: u32,
    ) -> SetupPayload {
        SetupPayload {
            version,
            vendor_id,
            product_id,
            commissioning_flow: flow,
            rendezvous_information: RendezvousInformationFlags(rendezvous),
            discriminator,
            passcode,
        }
    }

    /// A manual-code payload: only the discriminator and the passcode vary.
    fn manual_payload(
        vendor_id: u16,
        product_id: u16,
        discriminator: u16,
        passcode: u32,
    ) -> SetupPayload {
        sample_payload(
            0,
            vendor_id,
            product_id,
            CommissioningFlow::Standard,
            RendezvousInformationFlags::BLE,
            discriminator,
            passcode,
        )
    }

    /// The text of a `SetupPayloadParse` error; anything else is a test failure.
    fn parse_error_text<T: std::fmt::Debug>(result: Result<T>) -> TestResult<String> {
        match result {
            Err(MatterError::SetupPayloadParse(msg)) => Ok(msg),
            other => Err(format!("expected a setup payload parse error, got {other:?}").into()),
        }
    }

    #[test]
    fn pin_base38_decode_maps_every_alphabet_char_to_its_index() -> TestResult {
        // One character followed by the zero digit is a 2-char chunk worth
        // the character's index, which is the single decoded byte.
        for (index, ch) in (0u8..).zip("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ-.".chars()) {
            assert_eq!(base38_decode(&format!("{ch}0"))?, [index], "char {ch:?}");
        }
        Ok(())
    }

    #[test]
    fn pin_base38_decode_literal_bytes() -> TestResult {
        assert_eq!(
            hex::encode(base38_decode("0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ-.0")?),
            "b6d281b53425b496c8b3f86bb25a0fb1bcb2b01e562fd6"
        );
        // A chunk worth more than its bytes can hold keeps the low bytes.
        assert_eq!(hex::encode(base38_decode("..")?), "a3");
        assert_eq!(hex::encode(base38_decode("....")?), "0fd1");
        assert_eq!(hex::encode(base38_decode(".....")?), "5f08b9");
        assert_eq!(base38_decode("")?, Vec::<u8>::new());
        Ok(())
    }

    #[test]
    fn pin_base38_decode_error_texts() -> TestResult {
        for (input, want) in [
            ("0!", "base38: invalid char '!'"),
            ("a0", "base38: invalid char 'a'"),
            ("0", "base38: invalid trailing chunk of 1 char(s)"),
            ("000", "base38: invalid trailing chunk of 3 char(s)"),
            ("00000000", "base38: invalid trailing chunk of 3 char(s)"),
        ] {
            assert_eq!(parse_error_text(base38_decode(input))?, want, "{input:?}");
        }
        Ok(())
    }

    #[test]
    fn pin_base38_encode_literal_text() -> TestResult {
        let bytes: Vec<u8> = (0..=10).collect();
        assert_eq!(base38_encode(&bytes), "0-E207O.50ECM90NT10");
        assert_eq!(base38_encode(&[0xff, 0xff, 0xff]), "PLS18");
        assert_eq!(base38_encode(&[0xff, 0xff]), "NE71");
        assert_eq!(base38_encode(&[0xff]), "R6");
        assert_eq!(base38_encode(&[]), "");
        assert_eq!(base38_decode("0-E207O.50ECM90NT10")?, bytes);
        for byte in 0..=u8::MAX {
            assert_eq!(base38_decode(&base38_encode(&[byte]))?, [byte]);
        }
        Ok(())
    }

    #[test]
    fn pin_qr_literal_strings_round_trip() -> TestResult {
        let cases = [
            (
                sample_payload(
                    0,
                    0xFFF1,
                    0x8001,
                    CommissioningFlow::Standard,
                    2,
                    0xF00,
                    20_202_021,
                ),
                "MT:-24J042C00KA0648G00",
            ),
            // Every field at its largest valid value.
            (
                sample_payload(
                    7,
                    0xFFFF,
                    0xFFFF,
                    CommissioningFlow::Custom,
                    0xFF,
                    0xFFF,
                    99_999_998,
                ),
                "MT:PLS18T5R181DQ36B420",
            ),
            // Every field at its smallest valid value.
            (
                sample_payload(0, 0, 0, CommissioningFlow::Standard, 0, 0, 1),
                "MT:0000000000ID0000000",
            ),
            (
                sample_payload(
                    5,
                    0x1234,
                    0x5678,
                    CommissioningFlow::UserActionRequired,
                    0x15,
                    0xABC,
                    12_345_679,
                ),
                "MT:HS.163C244.ZG46Y900",
            ),
        ];
        for (expected, qr) in cases {
            assert_eq!(encode_qr_payload(&expected)?, qr);
            assert_eq!(parse_qr_payload(qr)?, expected);
        }
        Ok(())
    }

    #[test]
    fn pin_qr_parse_error_texts() -> TestResult {
        for (qr, want) in [
            // Commissioning flow 3, which the encoder cannot emit.
            ("MT:-24J0UBG00KA0648G00", "unknown commissioning flow 3"),
            ("MT:00000", "decoded 24 bits, expected at least 88"),
            ("XX:ABCDEFGH", "missing 'MT:' prefix"),
        ] {
            assert_eq!(parse_error_text(parse_qr_payload(qr))?, want, "{qr:?}");
        }
        Ok(())
    }

    #[test]
    fn pin_bit_writer_and_reader_literal_bytes() {
        let mut writer = BitWriter::new();
        writer.write(0b101, 3);
        writer.write(0xFFFF_FFFF, 27);
        writer.write(0x1234_5678, 32);
        writer.write(0, 4);
        writer.write(1, 1);
        let bytes = writer.into_bytes();
        assert_eq!(hex::encode(&bytes), "fdffff3f9e158d0404");
        let mut reader = BitReader::new(&bytes);
        assert_eq!(reader.read(3), 0b101);
        assert_eq!(reader.read(27), 0x07FF_FFFF);
        assert_eq!(reader.read(32), 0x1234_5678);
        assert_eq!(reader.read(4), 0);
        assert_eq!(reader.read(1), 1);
        assert_eq!(reader.read(0), 0);
    }

    #[test]
    fn pin_validate_rejects_each_forbidden_passcode() -> TestResult {
        let forbidden = [
            11_111_111_u32,
            22_222_222,
            33_333_333,
            44_444_444,
            55_555_555,
            66_666_666,
            77_777_777,
            88_888_888,
            12_345_678,
            87_654_321,
        ];
        for passcode in forbidden {
            let rejected = manual_payload(0, 0, 0, passcode);
            assert_eq!(
                parse_error_text(rejected.validate())?,
                "trivial / forbidden passcode",
                "{passcode}"
            );
            for neighbour in [passcode - 1, passcode + 1] {
                assert!(
                    manual_payload(0, 0, 0, neighbour).validate().is_ok(),
                    "{neighbour}"
                );
            }
        }
        Ok(())
    }

    #[test]
    fn pin_validate_range_error_texts() -> TestResult {
        let flow = CommissioningFlow::Standard;
        for (rejected, want) in [
            (sample_payload(8, 0, 0, flow, 0, 0, 1), "version 8 > 7"),
            (
                sample_payload(0, 0, 0, flow, 0, 0x1000, 1),
                "discriminator out of range",
            ),
            (
                sample_payload(0, 0, 0, flow, 0, 0, 0),
                "passcode 0 or > 99999998 is forbidden by the spec",
            ),
            (
                sample_payload(0, 0, 0, flow, 0, 0, 99_999_999),
                "passcode 0 or > 99999998 is forbidden by the spec",
            ),
        ] {
            assert_eq!(parse_error_text(rejected.validate())?, want);
        }
        assert!(
            sample_payload(7, 0xFFFF, 0xFFFF, flow, 0xFF, 0xFFF, 99_999_998)
                .validate()
                .is_ok()
        );
        Ok(())
    }

    #[test]
    fn pin_manual_codes_literal() -> TestResult {
        assert_eq!(
            parse_manual_pairing_code("34970112332")?,
            manual_payload(0, 0, 15, 20_202_021)
        );
        assert_eq!(
            parse_manual_pairing_code("749701123365521327694")?,
            manual_payload(65_521, 32_769, 15, 20_202_021)
        );
        let coded = |body: &str| format!("{body}{}", verhoeff_compute_check(body));
        assert_eq!(
            parse_manual_pairing_code(&coded("0000010000"))?,
            manual_payload(0, 0, 0, 1)
        );
        // The first digit says whether the maker and the product follow. No
        // code of today begins with 8 or 9.
        for body in [
            "5066932466",
            "14625715066552932769",
            "8999999999",
            "9000020000",
        ] {
            let text = parse_error_text(parse_manual_pairing_code(&coded(body)))?;
            assert_eq!(text, "the first digit does not fit the length", "{body}");
        }
        Ok(())
    }

    #[test]
    fn pin_manual_code_error_texts() -> TestResult {
        for (code, want) in [
            ("1234567890a", "manual code must be ASCII digits"),
            ("", "manual code must be 11 or 21 digits, got 0"),
            (
                "123456789012",
                "manual code must be 11 or 21 digits, got 12",
            ),
            ("34970112333", "Verhoeff check failed: expected 2, got 3"),
            ("400001000065536000017", "bad VID chunk"),
            ("400001000000001655367", "bad PID chunk"),
            (
                "00000000005",
                "passcode 0 or > 99999998 is forbidden by the spec",
            ),
        ] {
            assert_eq!(
                parse_error_text(parse_manual_pairing_code(code))?,
                want,
                "{code:?}"
            );
        }
        Ok(())
    }

    #[test]
    fn pin_verhoeff_literal_check_digits() {
        for (digits, check) in [
            ("", 0),
            ("0", 4),
            ("1", 5),
            ("236", 3),
            ("12345", 1),
            ("9876543210", 2),
            ("0000000000", 5),
            ("12345678901234567890", 1),
        ] {
            assert_eq!(verhoeff_compute_check(digits), check, "{digits:?}");
        }
    }

    #[test]
    fn what_is_printed_has_no_passcode_in_it() -> Result<()> {
        let payload = parse_manual_pairing_code("34970112332")?;
        assert_eq!(payload.passcode, 20_202_021);
        assert!(!format!("{payload:?}").contains("20202021"));
        Ok(())
    }
}
