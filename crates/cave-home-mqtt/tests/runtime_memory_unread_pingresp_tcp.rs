//! How much memory a client can make the listeners hold with packets whose
//! answers it does not read: 8 MiB of PINGREQ on the TCP listener, two
//! bytes each, and a PINGRESP for each of them (5.0 `[MQTT-3.12.4-1]`). An
//! answer that waits takes far more memory than its two bytes on the wire;
//! the listeners hold 16 MiB of answers for the connection and close it at
//! the one that does not fit. Compiled only with `--features runtime`, and
//! on Linux; see `unread/mod.rs` for how the memory is measured and why
//! this test has a binary to itself.
#![cfg(all(feature = "runtime", target_os = "linux"))]

mod unread;

use std::net::SocketAddr;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio::time::timeout;
use unread::{
    MIB, QUEUED_AT_MOST_KIB, TestResult, WAIT, connect, grew_by_at_most, peak_resident_kib,
};

/// By how much the peak resident memory may grow meanwhile: what waits for
/// one connection at most (16 MiB), and half of that again as room for the
/// allocator. The frames are two bytes each and do not count. One answer
/// held for each of the 4 194 304 PINGREQ would be many times this.
const ALLOWED_GROWTH_KIB: u64 = QUEUED_AT_MOST_KIB + QUEUED_AT_MOST_KIB / 2;

/// One client: CONNECT, the CONNACK, then `pingreqs` without a byte being
/// read, then whatever the broker sends until it has closed the connection
/// or has answered every PINGREQ.
async fn round(broker: SocketAddr, pingreqs: &[u8]) -> TestResult {
    let mut stream = TcpStream::connect(broker).await?;
    stream.write_all(&connect(b'm')).await?;
    // The CONNACK (5.0 §3.2): a fixed header of two bytes, then the flags,
    // Reason Code 0x00 and properties.
    let mut header = [0_u8; 2];
    timeout(WAIT, stream.read_exact(&mut header)).await??;
    let mut rest = vec![0_u8; usize::from(header[1])];
    timeout(WAIT, stream.read_exact(&mut rest)).await??;
    assert_eq!((header[0], rest.get(1)), (0x20, Some(&0x00)));

    // The broker may close the connection while the rest is being written;
    // the write fails then.
    let _ = timeout(WAIT, stream.write_all(pingreqs)).await?;
    let mut answered = 0;
    let mut chunk = vec![0_u8; 64 * 1024];
    while answered < pingreqs.len() {
        match timeout(WAIT, stream.read(&mut chunk)).await? {
            Ok(read) if read > 0 => answered += read,
            Ok(_) | Err(_) => break,
        }
    }
    Ok(())
}

#[tokio::test]
async fn pingreq_without_reading_the_answers_makes_the_listeners_hold_a_limited_amount()
-> TestResult {
    let broker = unread::broker(false).await?;
    // The packets are built before the first measurement, and one round
    // with 64 KiB of them comes first: what is set up once is not what is
    // measured.
    let pingreqs = [0xc0, 0x00].repeat(4 * MIB);
    round(broker, &pingreqs[..64 * 1024]).await?;
    let before = peak_resident_kib()?;
    round(broker, &pingreqs).await?;
    grew_by_at_most(
        ALLOWED_GROWTH_KIB,
        before,
        "8 MiB of PINGREQ whose answers are not read",
    )
}
