//! How much memory a client can make the listeners hold with one WebSocket
//! message full of packets whose answers it does not read: 8 MiB of
//! PINGREQ, the largest message the listener reads by default, in one
//! binary frame (5.0 `[MQTT-6.0.0-2]`: a frame holds any number of
//! packets). The listener holds the message and takes the packets from it
//! one at a time; the answers wait for the connection, 16 MiB of them at
//! most, and the connection is closed at the one that does not fit.
//! Compiled only with `--features runtime`, and on Linux; see
//! `unread/mod.rs` for how the memory is measured and why this test has a
//! binary to itself.
#![cfg(all(feature = "runtime", target_os = "linux"))]

mod unread;

use std::net::SocketAddr;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use unread::{
    MIB, QUEUED_AT_MOST_KIB, TestError, TestResult, WAIT, connect, grew_by_at_most,
    peak_resident_kib,
};

/// The size of the message: 8 MiB, which is 4 194 304 PINGREQ.
const MESSAGE: usize = 8 * MIB;

/// By how much the peak resident memory may grow meanwhile: what waits for
/// one connection at most (16 MiB), and the message three times (8 MiB
/// each): in the buffer the WebSocket library reads a frame into, as the
/// message the library hands over, and in the listener's buffer of
/// received bytes. One decoded packet and one answer held for each of the
/// PINGREQ would be many times this.
const ALLOWED_GROWTH_KIB: u64 = QUEUED_AT_MOST_KIB + 3 * 8 * 1024;

/// The header of a final binary frame from a client (RFC 6455 §5.2): the
/// payload length in the shortest of its three forms (seven bits, or 0x7e
/// and 16 bits, or 0x7f and 64 bits), the mask bit, and a masking key of
/// four zero bytes, which leaves the payload as it is (§5.3).
fn frame_header(payload: usize) -> Result<Vec<u8>, TestError> {
    let mut header = vec![0x82];
    if payload < 126 {
        header.push(0x80 | u8::try_from(payload)?);
    } else if let Ok(length) = u16::try_from(payload) {
        header.push(0x80 | 0x7e);
        header.extend_from_slice(&length.to_be_bytes());
    } else {
        header.push(0x80 | 0x7f);
        header.extend_from_slice(&u64::try_from(payload)?.to_be_bytes());
    }
    header.extend_from_slice(&[0x00; 4]);
    Ok(header)
}

/// One binary frame that holds `bytes` bytes of PINGREQ.
fn frame_of_pingreq(bytes: usize) -> Result<Vec<u8>, TestError> {
    let mut frame = frame_header(bytes)?;
    frame.extend([0xc0, 0x00].repeat(bytes / 2));
    Ok(frame)
}

/// Write `probe` every 10 milliseconds until a write fails: the broker has
/// given the network connection up. The client does not read meanwhile.
/// After [`WAIT`] it stops waiting and the test goes on; the measurement
/// tells what the broker held by then.
async fn until_the_connection_is_given_up(stream: &mut TcpStream, probe: &[u8]) {
    let given_up = async {
        while stream.write_all(probe).await.is_ok() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    let _ = timeout(WAIT, given_up).await;
}

/// One client: the upgrade (RFC 6455 §4.1), CONNECT in a frame of its own,
/// the CONNACK, then `frame`, which holds `pingreqs` bytes of PINGREQ. With
/// `unread`, not a byte is read until the broker has given the connection
/// up; a binary frame without a payload now and then tells when. Then the
/// client reads whatever the broker has sent, until the connection is over
/// or every PINGREQ has been answered.
async fn round(broker: SocketAddr, frame: &[u8], pingreqs: usize, unread: bool) -> TestResult {
    let mut stream = TcpStream::connect(broker).await?;
    let upgrade = format!(
        "GET /mqtt HTTP/1.1\r\nHost: {broker}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
    );
    stream.write_all(upgrade.as_bytes()).await?;
    let mut response = Vec::new();
    while !response.ends_with(b"\r\n\r\n") {
        response.push(timeout(WAIT, stream.read_u8()).await??);
    }
    assert!(response.starts_with(b"HTTP/1.1 101"), "{response:02x?}");

    let connect = connect(b'm');
    stream.write_all(&frame_header(connect.len())?).await?;
    stream.write_all(&connect).await?;
    // The CONNACK (5.0 §3.2) comes in a binary frame without a mask, with
    // a header of two bytes: a fixed header of two bytes, then the flags,
    // Reason Code 0x00 and properties.
    let mut header = [0_u8; 2];
    timeout(WAIT, stream.read_exact(&mut header)).await??;
    let mut connack = vec![0_u8; usize::from(header[1])];
    timeout(WAIT, stream.read_exact(&mut connack)).await??;
    assert_eq!(
        (header[0], connack.first(), connack.get(3)),
        (0x82, Some(&0x20), Some(&0x00))
    );

    // The broker may close the connection while the rest is being written;
    // the write fails then. Every PINGRESP comes in a frame of four bytes:
    // twice the two bytes of its PINGREQ.
    let _ = timeout(WAIT, stream.write_all(frame)).await?;
    if unread {
        until_the_connection_is_given_up(&mut stream, &frame_header(0)?).await;
    }
    let mut answered = 0;
    let mut chunk = vec![0_u8; 64 * 1024];
    while answered < 2 * pingreqs {
        let next = timeout(WAIT, stream.read(&mut chunk)).await;
        match next.map_err(|_| "the broker neither answered nor closed the connection in time")? {
            Ok(read) if read > 0 => answered += read,
            Ok(_) | Err(_) => break,
        }
    }
    Ok(())
}

#[tokio::test]
async fn pingreq_in_one_websocket_message_makes_the_listeners_hold_a_limited_amount() -> TestResult
{
    let broker = unread::broker(true)?;
    // The frames are built before the first measurement, and one round
    // with 32 KiB of PINGREQ comes first, in which the client reads and
    // every PINGREQ is answered: what is set up once is not what is
    // measured.
    let frame = frame_of_pingreq(MESSAGE)?;
    let first = 32 * 1024;
    round(broker, &frame_of_pingreq(first)?, first, false)
        .await
        .map_err(|error| format!("the round that is not measured: {error}"))?;
    let before = peak_resident_kib()?;
    round(broker, &frame, MESSAGE, true)
        .await
        .map_err(|error| format!("the round that is measured: {error}"))?;
    grew_by_at_most(
        ALLOWED_GROWTH_KIB,
        before,
        "8 MiB of PINGREQ in one WebSocket message whose answers are not read",
    )
}
