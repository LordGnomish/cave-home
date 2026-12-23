// SPDX-License-Identifier: Apache-2.0
//! The frames of ASH (Asynchronous Serial Host): what is on the line between
//! the hub and a Silicon Labs stick.
//!
//! From "UART-EZSP Gateway Protocol Reference" (UG101), Silicon Labs, version
//! 9.0.0, chapters "Frames", "Frame Formats" and "Protocol Operations". Who
//! sends which frame when is in [`link`](super::link).

use std::collections::VecDeque;

use crate::error::{Result, ZigbeeError};

/// Frame delimiter byte.
pub const FLAG: u8 = 0x7e;
/// Escape byte.
pub const ESCAPE: u8 = 0x7d;
/// XON byte.
pub const XON: u8 = 0x11;
/// XOFF byte.
pub const XOFF: u8 = 0x13;
/// SUBSTITUTE byte.
pub const SUBSTITUTE: u8 = 0x18;
/// CANCEL byte.
pub const CANCEL: u8 = 0x1a;

/// A decoded ASH frame (control byte + unstuffed payload).
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AshFrame {
    /// Control byte.
    pub control: u8,
    /// Frame payload (post-unstuff, CRC validated).
    pub payload: Vec<u8>,
}

impl AshFrame {
    /// Build a DATA frame with the given control byte and EZSP payload.
    #[must_use]
    pub const fn data(control: u8, payload: Vec<u8>) -> Self {
        Self { control, payload }
    }
}

/// Compute the CRC-16/CCITT (init 0xffff, poly 0x1021, MSB-first) over `bytes`.
///
/// Public so callers exercising the wire format (e.g. integration
/// tests against a real NCP) can verify checksums.
#[must_use]
pub fn crc_ccitt(bytes: &[u8]) -> u16 {
    let mut crc: u16 = 0xffff;
    for &b in bytes {
        crc ^= u16::from(b) << 8;
        for _ in 0..8 {
            if (crc & 0x8000) != 0 {
                crc = (crc << 1) ^ 0x1021;
            } else {
                crc <<= 1;
            }
        }
    }
    crc
}

/// Encode `bytes` with ASH byte-stuffing (no CRC, no FLAG sentinel).
///
/// The transformation: for every byte in {FLAG, ESCAPE, XON, XOFF,
/// SUBSTITUTE, CANCEL}, emit ESCAPE then byte ^ 0x20.
#[must_use]
pub fn byte_stuff(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(bytes.len() + bytes.len() / 8);
    for &b in bytes {
        if matches!(b, FLAG | ESCAPE | XON | XOFF | SUBSTITUTE | CANCEL) {
            out.push(ESCAPE);
            out.push(b ^ 0x20);
        } else {
            out.push(b);
        }
    }
    out
}

/// Undo ASH byte-stuffing. Returns the original bytes.
///
/// # Errors
/// Returns [`ZigbeeError::Integrity`] if an ESCAPE is at the end of input
/// (no byte to un-escape).
pub fn byte_unstuff(bytes: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == ESCAPE {
            if i + 1 >= bytes.len() {
                return Err(ZigbeeError::Integrity("trailing ASH escape"));
            }
            out.push(bytes[i + 1] ^ 0x20);
            i += 2;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    Ok(out)
}

/// XOR `data` with the pseudo-random sequence of the reference ("Data
/// Randomization"). Doing it again brings the data back.
pub fn randomise(data: &mut [u8]) {
    let mut random = 0x42_u8;
    for byte in data {
        *byte ^= random;
        random = if random & 1 == 0 {
            random >> 1
        } else {
            (random >> 1) ^ 0xb8
        };
    }
}

/// What a frame says ("Control Byte" and "Frame Formats").
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Frame {
    /// An EZSP frame.
    Data {
        /// Its number, 0 to 7.
        number: u8,
        /// The number of the frame the sender expects next.
        ack: u8,
        /// Whether it has been sent before.
        again: bool,
        /// The EZSP frame itself.
        data: Vec<u8>,
    },
    /// Everything up to `ack` has arrived.
    Ack {
        ack: u8,
        /// `false`: do not send callbacks for the moment.
        ready: bool,
    },
    /// Send everything from `ack` on once more.
    Nak { ack: u8, ready: bool },
    /// The host asks the stick to start afresh.
    Reset,
    /// The stick has started afresh, for the reason `code`.
    ResetAck { version: u8, code: u8 },
    /// The stick has failed, for the reason `code`.
    Error { version: u8, code: u8 },
}

impl Frame {
    /// The bytes for the line, with everything around them.
    #[must_use]
    pub fn to_bytes(&self) -> Vec<u8> {
        let flow = |kind: u8, ack: u8, ready: bool| kind | (u8::from(!ready) << 3) | (ack & 7);
        let (control, payload) = match self {
            Self::Data {
                number,
                ack,
                again,
                data,
            } => {
                let mut data = data.clone();
                randomise(&mut data);
                let control = ((number & 7) << 4) | (u8::from(*again) << 3) | (ack & 7);
                (control, data)
            }
            Self::Ack { ack, ready } => (flow(0x80, *ack, *ready), Vec::new()),
            Self::Nak { ack, ready } => (flow(0xa0, *ack, *ready), Vec::new()),
            Self::Reset => (0xc0, Vec::new()),
            Self::ResetAck { version, code } => (0xc1, vec![*version, *code]),
            Self::Error { version, code } => (0xc2, vec![*version, *code]),
        };
        let bytes = AshFramer::encode(&AshFrame { control, payload });
        if *self == Self::Reset {
            // It ends whatever noise is on the line before it.
            [&[CANCEL], bytes.as_slice()].concat()
        } else {
            bytes
        }
    }

    /// What `frame` says.
    ///
    /// # Errors
    /// Returns [`ZigbeeError::Integrity`] if its kind is not known or its
    /// length is not that of its kind.
    pub fn from_ash(frame: &AshFrame) -> Result<Self> {
        let control = frame.control;
        let ack = control & 7;
        let ready = control & 0x08 == 0;
        // Bit 4 of the acknowledgements is reserved and may be either.
        match (control, frame.payload.as_slice()) {
            (0x00..=0x7f, payload) if (3..=128).contains(&payload.len()) => {
                let mut data = payload.to_vec();
                randomise(&mut data);
                Ok(Self::Data {
                    number: (control >> 4) & 7,
                    ack,
                    again: control & 0x08 != 0,
                    data,
                })
            }
            (0x80..=0x9f, []) => Ok(Self::Ack { ack, ready }),
            (0xa0..=0xbf, []) => Ok(Self::Nak { ack, ready }),
            (0xc0, []) => Ok(Self::Reset),
            (0xc1, [version, code]) => Ok(Self::ResetAck {
                version: *version,
                code: *code,
            }),
            (0xc2, [version, code]) => Ok(Self::Error {
                version: *version,
                code: *code,
            }),
            _ => Err(ZigbeeError::Integrity("ash frame of no known form")),
        }
    }
}

/// The most a frame can take on the line: a control byte, 128 bytes of data
/// and the CRC, each of them escaped.
const LONGEST: usize = 2 * 131;

/// Turns what arrives on the line into [`AshFrame`]s ("Receiving Frames").
#[derive(Debug, Default)]
pub struct AshFramer {
    /// What has arrived since the last flag, as it is on the line.
    partial: Vec<u8>,
    /// Whether everything up to the next flag is to be thrown away.
    spoilt: bool,
    /// What is between flags that have arrived.
    waiting: VecDeque<Option<Vec<u8>>>,
}

impl AshFramer {
    /// Construct an empty framer.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// How many bytes of a frame that has not ended yet are kept.
    #[must_use]
    pub fn buffered(&self) -> usize {
        self.partial.len()
    }

    /// Take what has arrived on the line.
    pub fn push(&mut self, chunk: &[u8]) {
        for byte in chunk {
            match *byte {
                FLAG => {
                    let body = std::mem::take(&mut self.partial);
                    if std::mem::take(&mut self.spoilt) {
                        self.waiting.push_back(None);
                    } else if !body.is_empty() {
                        self.waiting.push_back(Some(body));
                    }
                }
                CANCEL => {
                    self.partial.clear();
                    self.spoilt = false;
                }
                SUBSTITUTE => self.spoilt = true,
                XON | XOFF => {}
                byte if self.partial.len() < LONGEST => self.partial.push(byte),
                _ => self.spoilt = true,
            }
        }
    }

    /// The next frame that has arrived, or what is wrong with it.
    pub fn next_frame(&mut self) -> Option<Result<AshFrame>> {
        let body = self.waiting.pop_front()?;
        Some(body.map_or_else(
            || Err(ZigbeeError::Integrity("ash frame spoilt on the line")),
            |body| Self::decode(&body),
        ))
    }

    fn decode(body: &[u8]) -> Result<AshFrame> {
        let unstuffed = byte_unstuff(body)?;
        let Some((data, crc)) = unstuffed.split_last_chunk::<2>() else {
            return Err(ZigbeeError::Integrity("ash frame too short"));
        };
        let Some((control, payload)) = data.split_first() else {
            return Err(ZigbeeError::Integrity("ash frame too short"));
        };
        if u16::from_be_bytes(*crc) != crc_ccitt(data) {
            return Err(ZigbeeError::Integrity("ash crc mismatch"));
        }
        Ok(AshFrame {
            control: *control,
            payload: payload.to_vec(),
        })
    }

    /// Feed more bytes; return the (possibly empty) list of decoded frames.
    ///
    /// # Errors
    /// Returns [`ZigbeeError::Integrity`] for the first frame that is not
    /// valid. Those behind it come with the next call.
    pub fn feed(&mut self, chunk: &[u8]) -> Result<Vec<AshFrame>> {
        self.push(chunk);
        std::iter::from_fn(|| self.next_frame()).collect()
    }

    /// Encode an [`AshFrame`] for transmission (control + payload + CRC, byte-stuffed, FLAG-terminated).
    #[must_use]
    pub fn encode(frame: &AshFrame) -> Vec<u8> {
        let mut data = Vec::with_capacity(1 + frame.payload.len() + 2);
        data.push(frame.control);
        data.extend_from_slice(&frame.payload);
        let crc = crc_ccitt(&data);
        data.extend_from_slice(&crc.to_be_bytes());
        let mut stuffed = byte_stuff(&data);
        stuffed.push(FLAG);
        stuffed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type TestResult = std::result::Result<(), Box<dyn std::error::Error>>;

    #[test]
    fn crc_ccitt_known_vector() {
        // Spec test vector: CRC over the single byte 0x00 with init 0xffff
        // is 0xe1f0; over "123456789" the CRC-16/CCITT-FALSE is 0x29b1.
        assert_eq!(crc_ccitt(b"123456789"), 0x29b1);
    }

    #[test]
    fn byte_stuff_round_trip_no_special_bytes() -> TestResult {
        let original = b"\x01\x02\x03\xab";
        let stuffed = byte_stuff(original);
        assert_eq!(stuffed, original);
        let back = byte_unstuff(&stuffed)?;
        assert_eq!(back, original);
        Ok(())
    }

    #[test]
    fn byte_stuff_escapes_flag() -> TestResult {
        let stuffed = byte_stuff(&[0x7e]);
        assert_eq!(stuffed, vec![0x7d, 0x5e]);
        assert_eq!(byte_unstuff(&stuffed)?, vec![0x7e]);
        Ok(())
    }

    #[test]
    fn byte_stuff_escapes_xon_and_xoff() -> TestResult {
        let stuffed = byte_stuff(&[XON, XOFF]);
        assert_eq!(stuffed, vec![ESCAPE, XON ^ 0x20, ESCAPE, XOFF ^ 0x20]);
        assert_eq!(byte_unstuff(&stuffed)?, vec![XON, XOFF]);
        Ok(())
    }

    #[test]
    fn byte_unstuff_rejects_trailing_escape() {
        assert!(matches!(
            byte_unstuff(&[ESCAPE]),
            Err(ZigbeeError::Integrity(_))
        ));
    }

    #[test]
    fn framer_round_trip_single_frame() -> TestResult {
        let f = AshFrame::data(0x81, vec![0x00, 0x01, 0x02]);
        let bytes = AshFramer::encode(&f);
        // Last byte must be FLAG.
        assert_eq!(*bytes.last().ok_or("bytes.last() is None")?, FLAG);
        let mut framer = AshFramer::new();
        let decoded = framer.feed(&bytes)?;
        assert_eq!(decoded, vec![f]);
        Ok(())
    }

    #[test]
    fn framer_handles_two_frames_in_one_chunk() -> TestResult {
        let f1 = AshFrame::data(0x10, vec![0xaa]);
        let f2 = AshFrame::data(0x11, vec![0xbb, 0xcc]);
        let mut chunk = AshFramer::encode(&f1);
        chunk.extend(AshFramer::encode(&f2));
        let mut framer = AshFramer::new();
        let decoded = framer.feed(&chunk)?;
        assert_eq!(decoded, vec![f1, f2]);
        Ok(())
    }

    #[test]
    fn framer_handles_split_chunks() -> TestResult {
        let f = AshFrame::data(0x20, vec![0x7e, 0x7d, 0x11]);
        let bytes = AshFramer::encode(&f);
        let (head, tail) = bytes.split_at(3);
        let mut framer = AshFramer::new();
        assert_eq!(framer.feed(head)?, [] as [AshFrame; 0]);
        let decoded = framer.feed(tail)?;
        assert_eq!(decoded, vec![f]);
        Ok(())
    }

    #[test]
    fn framer_detects_crc_corruption() {
        let f = AshFrame::data(0x30, vec![0xde, 0xad]);
        let mut bytes = AshFramer::encode(&f);
        // Flip a byte before the trailing FLAG.
        let last_data_idx = bytes.len() - 2;
        bytes[last_data_idx] ^= 0x01;
        let mut framer = AshFramer::new();
        assert!(matches!(
            framer.feed(&bytes),
            Err(ZigbeeError::Integrity(_))
        ));
    }

    #[test]
    fn framer_error_consumes_only_the_bad_frame() -> TestResult {
        // one byte cannot hold control + CRC; a good frame follows in the same chunk
        let good = AshFrame::data(0x25, vec![0x01, 0x02]);
        let mut chunk = vec![0x00, FLAG];
        chunk.extend(AshFramer::encode(&good));
        let mut framer = AshFramer::new();
        assert!(matches!(
            framer.feed(&chunk),
            Err(ZigbeeError::Integrity(_))
        ));
        // the bad frame is gone, the good one is still buffered
        assert_eq!(framer.feed(&[])?, vec![good]);
        Ok(())
    }

    #[test]
    fn framer_drops_garbage_between_flags() -> TestResult {
        // Garbage then valid frame.
        let valid = AshFramer::encode(&AshFrame::data(0x42, vec![0x01]));
        let mut chunk = vec![FLAG, FLAG]; // empty garbage frames
        chunk.extend(valid);
        let mut framer = AshFramer::new();
        let decoded = framer.feed(&chunk)?;
        assert_eq!(decoded.len(), 1);
        assert_eq!(decoded[0].control, 0x42);
        Ok(())
    }
}
