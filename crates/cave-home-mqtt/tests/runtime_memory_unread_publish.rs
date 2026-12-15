//! How much memory a subscriber that does not read can make the listeners
//! hold: a publisher sends 64 messages of 1 MiB at `QoS` 0 to a topic the
//! subscriber has subscribed to. The listeners hold 16 MiB for the
//! subscriber's connection and not the rest. Compiled only with `--features
//! runtime`, and on Linux; see `unread/mod.rs` for how the memory is
//! measured and why this test has a binary to itself.
#![cfg(all(feature = "runtime", target_os = "linux"))]

mod unread;

use std::net::SocketAddr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use unread::{
    MIB, QUEUED_AT_MOST_KIB, TestError, TestResult, WAIT, connect, grew_by_at_most,
    peak_resident_kib,
};

/// How many messages the publisher sends: 64 MiB, four times what waits for
/// one connection at most.
const MESSAGES: usize = 64;

/// By how much the peak resident memory may grow meanwhile: what waits for
/// one connection at most (16 MiB), and 8 MiB — eight messages — on top.
/// Four messages are on their way at any time (the frame that is being
/// read, the packet decoded from it, the packet the writer is writing and
/// its encoded form); the rest is room for the allocator. All 64 messages
/// together are more than twice this.
const ALLOWED_GROWTH_KIB: u64 = QUEUED_AT_MOST_KIB + 8 * 1024;

/// A 5.0 PUBLISH at `QoS` 0 (§3.3) on the topic "t" with `payload` bytes of
/// payload: the fixed header, the topic name, an empty property block.
fn publish(payload: usize) -> Result<Vec<u8>, TestError> {
    let mut remaining = 4 + payload;
    let mut out = vec![0x30];
    // The Remaining Length (§1.5.5): seven bits a byte, least significant
    // group first.
    loop {
        let digit = u8::try_from(remaining % 128)?;
        remaining /= 128;
        out.push(if remaining > 0 { digit | 0x80 } else { digit });
        if remaining == 0 {
            break;
        }
    }
    out.extend_from_slice(&[0x00, 0x01, b't', 0x00]);
    out.resize(out.len() + payload, 0x5a);
    Ok(out)
}

/// A client whose CONNECT has been accepted: the CONNACK (§3.2) is a fixed
/// header of two bytes, then the flags, Reason Code 0x00 and properties.
async fn client(broker: SocketAddr, client_id: u8) -> Result<TcpStream, TestError> {
    let mut stream = TcpStream::connect(broker).await?;
    stream.write_all(&connect(client_id)).await?;
    let mut header = [0_u8; 2];
    timeout(WAIT, stream.read_exact(&mut header)).await??;
    let mut rest = vec![0_u8; usize::from(header[1])];
    timeout(WAIT, stream.read_exact(&mut rest)).await??;
    assert_eq!((header[0], rest.get(1)), (0x20, Some(&0x00)));
    Ok(stream)
}

/// One subscriber and one publisher: the subscriber subscribes to "t" and
/// reads nothing after the SUBACK; the publisher sends `message` `messages`
/// times and then a PINGREQ. When that has been answered, the broker has
/// dealt with every message.
async fn round(broker: SocketAddr, message: &[u8], messages: usize) -> TestResult {
    let mut subscriber = client(broker, b's').await?;
    // SUBSCRIBE (§3.8): packet identifier 1, no properties, the topic
    // filter "t" with the Subscription Options 0. The SUBACK (§3.9) has
    // six bytes.
    let subscribe = [0x82, 0x07, 0x00, 0x01, 0x00, 0x00, 0x01, b't', 0x00];
    subscriber.write_all(&subscribe).await?;
    let mut suback = [0_u8; 6];
    timeout(WAIT, subscriber.read_exact(&mut suback)).await??;
    assert_eq!(suback, [0x90, 0x04, 0x00, 0x01, 0x00, 0x00]);

    let mut publisher = client(broker, b'p').await?;
    for _ in 0..messages {
        timeout(WAIT, publisher.write_all(message)).await??;
    }
    publisher.write_all(&[0xc0, 0x00]).await?;
    let mut pingresp = [0_u8; 2];
    timeout(WAIT, publisher.read_exact(&mut pingresp)).await??;
    assert_eq!(pingresp, [0xd0, 0x00]);
    Ok(())
}

#[tokio::test]
async fn a_subscriber_that_does_not_read_makes_the_listeners_hold_a_limited_amount() -> TestResult {
    let broker = unread::broker(false).await?;
    // The message is built before the first measurement, and one round
    // with two messages comes first: what is set up once is not what is
    // measured.
    let message = publish(MIB)?;
    round(broker, &message, 2).await?;
    let before = peak_resident_kib()?;
    round(broker, &message, MESSAGES).await?;
    grew_by_at_most(
        ALLOWED_GROWTH_KIB,
        before,
        "64 messages of 1 MiB for a subscriber that does not read",
    )
}
