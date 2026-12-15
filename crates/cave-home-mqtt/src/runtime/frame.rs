//! Async MQTT packet framing over byte streams (§2.1.4 Remaining Length).
//!
//! A fixed header announces the size of its packet before a byte of the body
//! has arrived. The readers here do not take it at its word: the buffer of a
//! frame grows with the bytes that have actually been received
//! ([`READ_AHEAD`]), and [`read_frame_within`] does not read a packet that
//! is announced larger than the maximum packet size of its listener.

use crate::codec::decode_var_int;
use crate::v5::Error;
use crate::v5::codec::{decode_v5, encode_v5};
use crate::v5::packet::PacketV5;
use std::io::{self, ErrorKind};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// How far the buffer of a frame is allowed ahead of the bytes that have
/// arrived: the body is read in steps of at most this many bytes, and the
/// buffer has room for one step, or for as much again as it already holds —
/// never for more than the packet.
pub(super) const READ_AHEAD: usize = 16 * 1024;

/// What [`read_frame_within`] found at the front of a stream.
#[derive(Debug, PartialEq, Eq)]
pub(super) enum Inbound {
    /// One whole control packet as raw bytes.
    Frame(Vec<u8>),
    /// A fixed header that announces a packet above the maximum packet
    /// size. Nothing of the packet's body has been read.
    TooLarge,
    /// A clean end-of-stream before any byte of a new packet.
    End,
}

/// Read one whole MQTT control packet from `r` as raw bytes.
///
/// A frame is the first header byte, the Remaining Length and that many
/// bytes of body. The fixed header is the same in MQTT 3.1.1 and 5.0, so
/// this is the framing both versions share. Returns `Ok(None)` on a clean
/// end-of-stream before any byte of a new packet.
///
/// The size of the frame is limited by the protocol only (268 435 460
/// bytes, §2.1.4); what is allocated for it follows the bytes that arrive.
///
/// # Errors
/// Returns the stream's own error (`UnexpectedEof` when it ends inside a
/// packet), and `InvalidData` for a Remaining Length of more than four
/// bytes.
pub async fn read_frame<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<Option<Vec<u8>>> {
    match read_frame_within(r, usize::MAX).await? {
        Inbound::Frame(frame) => Ok(Some(frame)),
        Inbound::End => Ok(None),
        Inbound::TooLarge => Err(io::Error::new(
            ErrorKind::InvalidData,
            "packet above the maximum packet size",
        )),
    }
}

/// Read one whole MQTT control packet of at most `max_packet_size` bytes
/// from `r` as raw bytes.
///
/// The size of a packet is counted from its first header byte to the last
/// byte of its body (§2.1.4, §3.2.2.3.6) and is known once the fixed header
/// has been read. A packet that is announced larger is
/// [`Inbound::TooLarge`]: its body is neither waited for nor allocated.
///
/// # Errors
/// Returns the stream's own error (`UnexpectedEof` when it ends inside a
/// packet), and `InvalidData` for a Remaining Length of more than four
/// bytes.
pub(super) async fn read_frame_within<R>(r: &mut R, max_packet_size: usize) -> io::Result<Inbound>
where
    R: AsyncRead + Unpin,
{
    let mut frame = Vec::new();
    let Some(size) = read_fixed_header(r, &mut frame).await? else {
        return Ok(Inbound::End);
    };
    if size > max_packet_size {
        return Ok(Inbound::TooLarge);
    }
    read_body(r, &mut frame, size).await?;
    Ok(Inbound::Frame(frame))
}

/// Read a fixed header into `frame` and return the size of the whole packet
/// it announces, `None` on a clean end-of-stream before its first byte.
async fn read_fixed_header<R>(r: &mut R, frame: &mut Vec<u8>) -> io::Result<Option<usize>>
where
    R: AsyncRead + Unpin,
{
    let mut first = [0u8; 1];
    match r.read_exact(&mut first).await {
        Ok(_) => {}
        Err(e) if e.kind() == ErrorKind::UnexpectedEof => return Ok(None),
        Err(e) => return Err(e),
    }

    // §2.1.4 Remaining Length — up to four continuation bytes.
    frame.push(first[0]);
    let mut multiplier: usize = 1;
    let mut remaining: usize = 0;
    loop {
        let mut b = [0u8; 1];
        r.read_exact(&mut b).await?;
        frame.push(b[0]);
        remaining += usize::from(b[0] & 0x7f) * multiplier;
        if b[0] & 0x80 == 0 {
            break;
        }
        multiplier *= 128;
        if multiplier > 128 * 128 * 128 {
            return Err(io::Error::new(
                ErrorKind::InvalidData,
                "malformed Remaining Length",
            ));
        }
    }
    Ok(Some(frame.len() + remaining))
}

/// Read the rest of a packet of `size` bytes into `frame`, which holds its
/// fixed header.
///
/// `frame` grows as the bytes arrive, at most [`READ_AHEAD`] bytes at a
/// time; its capacity is extended to twice what it holds (so that a large
/// packet is not copied over and over) or by one step, and never beyond
/// `size`. A peer that announces a large packet and sends little of it has
/// little allocated for it.
async fn read_body<R>(r: &mut R, frame: &mut Vec<u8>, size: usize) -> io::Result<()>
where
    R: AsyncRead + Unpin,
{
    while frame.len() < size {
        let have = frame.len();
        let step = (size - have).min(READ_AHEAD);
        if frame.capacity() < have + step {
            let capacity = (have * 2).clamp(have + step, size);
            frame.reserve_exact(capacity - have);
        }
        frame.resize(have + step, 0);
        r.read_exact(&mut frame[have..]).await?;
    }
    Ok(())
}

/// Whether the fixed header at the front of `buf` announces a packet of more
/// than `max_packet_size` bytes. `false` while the header is incomplete; a
/// malformed Remaining Length is left for the decoder to report.
pub(super) fn announces_more_than(buf: &[u8], max_packet_size: usize) -> bool {
    let Some((_first, rest)) = buf.split_first() else {
        return false;
    };
    decode_var_int(rest).is_ok_and(|(remaining, len_bytes)| {
        let remaining = usize::try_from(remaining).unwrap_or(usize::MAX);
        (1 + len_bytes).saturating_add(remaining) > max_packet_size
    })
}

/// Whether `buf` starts with the first header byte of a CONNECT (§3.1.1).
/// Nothing else is decoded before a connection's CONNECT has been accepted
/// (`[MQTT-3.1.0-1]`).
pub(super) fn starts_with_connect(buf: &[u8]) -> bool {
    buf.first().is_some_and(|first| first >> 4 == 1)
}

/// Read one whole MQTT 5.0 control packet from `r`. Returns `Ok(None)` on a
/// clean end-of-stream before any byte of a new packet.
///
/// # Errors
/// Returns the stream's own error (`UnexpectedEof` when it ends inside a
/// packet), and `InvalidData` for a Remaining Length of more than four
/// bytes or a packet the decoder refuses.
pub async fn read_packet<R: AsyncRead + Unpin>(r: &mut R) -> io::Result<Option<PacketV5>> {
    let Some(frame) = read_frame(r).await? else {
        return Ok(None);
    };
    let (packet, _used) =
        decode_v5(&frame).map_err(|e| io::Error::new(ErrorKind::InvalidData, e.to_string()))?;
    Ok(Some(packet))
}

/// Encode and write one MQTT control packet, flushing the stream.
///
/// # Errors
/// Returns `InvalidData` when the packet cannot be encoded (nothing is
/// written then), and the stream's own error when writing or flushing
/// fails.
pub async fn write_packet<W: AsyncWrite + Unpin>(w: &mut W, packet: &PacketV5) -> io::Result<()> {
    let buf =
        encode_v5(packet).map_err(|e| io::Error::new(ErrorKind::InvalidData, e.to_string()))?;
    w.write_all(&buf).await?;
    w.flush().await
}

/// Decode as many whole packets as are fully present at the front of
/// `buf`, removing them.
///
/// For a transport that delivers several or partial MQTT packets at once,
/// such as a binary WebSocket message (§6 MQTT-over-WS).
///
/// Every whole packet in `buf` is decoded before any of them is returned,
/// so the list takes memory for all of them at once: with a large buffer
/// of small packets a multiple of the buffer, because a decoded packet
/// takes more room than its bytes did. Give it buffers of a size that
/// allows for that. The listeners of this crate do not use it: they decode
/// one packet, serve it, and decode the next.
///
/// # Errors
/// Returns `InvalidData` for a packet the decoder refuses; the packets in
/// front of it have been removed from `buf` by then, and are not returned.
pub fn drain_packets(buf: &mut Vec<u8>) -> io::Result<Vec<PacketV5>> {
    let mut out = Vec::new();
    let mut decoded = 0;
    let end = loop {
        match decode_v5(&buf[decoded..]) {
            Ok((packet, used)) => {
                decoded += used;
                out.push(packet);
            }
            Err(Error::Underflow { .. }) => break Ok(out), // wait for more bytes
            Err(error) => break Err(io::Error::new(ErrorKind::InvalidData, error.to_string())),
        }
    };
    buf.drain(..decoded);
    end
}

#[cfg(test)]
mod tests {
    use super::{
        Inbound, READ_AHEAD, announces_more_than, read_body, read_fixed_header, read_frame_within,
        starts_with_connect,
    };
    use std::io::ErrorKind;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// The largest packet the protocol can frame: one header byte, four
    /// bytes of Remaining Length, 268 435 455 bytes of body (§2.1.4).
    const LARGEST: usize = 268_435_460;

    #[tokio::test]
    async fn the_buffer_of_a_frame_follows_the_bytes_that_arrive() -> TestResult {
        // The fixed header announces the largest packet there is; then the
        // stream delivers `sent` bytes of body and ends.
        for sent in [0, 1, 1000, READ_AHEAD, 100_000] {
            let mut bytes = vec![0x30, 0xff, 0xff, 0xff, 0x7f];
            bytes.resize(5 + sent, 0x5a);
            let mut stream: &[u8] = &bytes;
            let mut frame = Vec::new();
            let size = read_fixed_header(&mut stream, &mut frame).await?;
            assert_eq!(size, Some(LARGEST));
            let cut_short = read_body(&mut stream, &mut frame, LARGEST).await;
            assert_eq!(
                cut_short.map_err(|error| error.kind()),
                Err(ErrorKind::UnexpectedEof)
            );
            // Room for what arrived twice over, or for one more step: not
            // for the 256 MiB the header spoke of.
            let bound = (2 * (5 + sent)).max(5 + sent + READ_AHEAD);
            assert!(
                frame.capacity() <= bound,
                "{sent} bytes sent, room for {}",
                frame.capacity()
            );
        }
        Ok(())
    }

    #[tokio::test]
    async fn the_buffer_of_a_frame_is_never_larger_than_the_packet() -> TestResult {
        for body in [0_usize, 1, 127, 128, READ_AHEAD - 3, READ_AHEAD, 100_000] {
            // The first header byte, the Remaining Length, the body.
            let mut bytes = vec![0x30];
            let mut left = body;
            loop {
                let digit = u8::try_from(left % 128)?;
                left /= 128;
                bytes.push(if left > 0 { digit | 0x80 } else { digit });
                if left == 0 {
                    break;
                }
            }
            bytes.resize(bytes.len() + body, 0x5a);
            let mut stream: &[u8] = &bytes;
            let Inbound::Frame(frame) = read_frame_within(&mut stream, usize::MAX).await? else {
                return Err("no frame".into());
            };
            assert_eq!(frame, bytes);
            assert!(frame.capacity() <= bytes.len().max(8), "{body}");
            assert_eq!(stream, [0_u8; 0]);
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_packet_above_the_maximum_is_not_read() -> TestResult {
        // 2 bytes of fixed header and 3 of body: a packet of 5 bytes.
        let bytes = [0x30, 0x03, 0x00, 0x01, b't', 0xc0, 0x00];
        let mut stream: &[u8] = &bytes;
        assert_eq!(read_frame_within(&mut stream, 4).await?, Inbound::TooLarge);
        // The fixed header has been read, the body has not.
        assert_eq!(stream, &bytes[2..]);

        // A packet of exactly the maximum is read, and the next one after it.
        let mut stream: &[u8] = &bytes;
        assert_eq!(
            read_frame_within(&mut stream, 5).await?,
            Inbound::Frame(bytes[..5].to_vec())
        );
        assert_eq!(
            read_frame_within(&mut stream, 5).await?,
            Inbound::Frame(vec![0xc0, 0x00])
        );
        assert_eq!(read_frame_within(&mut stream, 5).await?, Inbound::End);

        // The largest Remaining Length, and nothing after it.
        let mut stream: &[u8] = &[0x30, 0xff, 0xff, 0xff, 0x7f];
        assert_eq!(
            read_frame_within(&mut stream, LARGEST - 1).await?,
            Inbound::TooLarge
        );
        Ok(())
    }

    #[test]
    fn a_fixed_header_tells_the_size_of_its_packet_before_the_body_is_there() {
        // Incomplete headers announce nothing yet.
        assert!(!announces_more_than(&[], 1));
        assert!(!announces_more_than(&[0x30], 1));
        assert!(!announces_more_than(&[0x30, 0xff, 0xff], 1));
        // Header and body are counted: 2 + 3 bytes.
        assert!(announces_more_than(&[0x30, 0x03], 4));
        assert!(!announces_more_than(&[0x30, 0x03], 5));
        assert!(!announces_more_than(&[0x30, 0x03, 0x00, 0x01, b't'], 5));
        let largest = [0x30, 0xff, 0xff, 0xff, 0x7f];
        assert!(announces_more_than(&largest, LARGEST - 1));
        assert!(!announces_more_than(&largest, LARGEST));
        assert!(!announces_more_than(&largest, usize::MAX));
        // A Remaining Length that does not end is the decoder's to refuse.
        assert!(!announces_more_than(&[0x30, 0xff, 0xff, 0xff, 0xff], 1));
    }

    #[test]
    fn only_packet_type_1_starts_a_connect() {
        assert!(starts_with_connect(&[0x10, 0x00]));
        assert!(starts_with_connect(&[0x1f]));
        assert!(!starts_with_connect(&[]));
        assert!(!starts_with_connect(&[0x30, 0x00]));
        assert!(!starts_with_connect(&[0x00]));
        assert!(!starts_with_connect(&[0x20, 0x02, 0x00, 0x00]));
    }
}
