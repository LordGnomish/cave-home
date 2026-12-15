//! What the `runtime_memory_unread_*` tests share.
//!
//! In each of those tests a client sends packets and does not read what the
//! broker sends in return. What is not read waits at the listeners, and the
//! listeners hold a limited amount for one connection: by default 16 MiB,
//! counted as the memory the waiting packets take. The tests measure by how
//! much the peak resident memory of the process grows meanwhile; it may
//! grow by about that limit and by the frames that are on their way, not
//! with the number of packets.
//!
//! `/proc/self/status` tells the peak ("high water mark", `VmHWM`). It never
//! goes down, so every scenario is a test binary of its own, with nothing
//! else in it. The clients of these tests are plain TCP connections that
//! write buffers built before the first measurement, so that what they
//! take themselves is not part of the growth. The broker runs on a thread
//! and a runtime of its own: whatever keeps a listener busy, a wait of the
//! test ends when its time is up.

use cave_home_mqtt::broker::auth::Authenticator;
use cave_home_mqtt::broker::{Broker, BrokerConfig};
use cave_home_mqtt::runtime::Server;
use std::net::SocketAddr;
use std::time::Duration;
use tokio::net::TcpListener;

pub type TestError = Box<dyn std::error::Error + Send + Sync>;
pub type TestResult = Result<(), TestError>;

/// Upper bound for any single step.
pub const WAIT: Duration = Duration::from_secs(60);

pub const MIB: usize = 1024 * 1024;

/// What waits for one connection at most at a server with the default
/// settings, in KiB: 16 MiB.
pub const QUEUED_AT_MOST_KIB: u64 = 16 * 1024;

/// A broker that anyone may use, behind a server with the default settings
/// on one listener: the WebSocket listener with `websocket`, the TCP
/// listener without. It is served on a thread and a runtime of its own for
/// as long as the process lives.
pub fn broker(websocket: bool) -> Result<SocketAddr, TestError> {
    let mut auth = Authenticator::default();
    auth.set_anonymous(true);
    auth.set_default_allow(true);
    let server = Server::new(Broker::new(BrokerConfig::default(), auth));
    let listener = std::net::TcpListener::bind("127.0.0.1:0")?;
    listener.set_nonblocking(true)?;
    let address = listener.local_addr()?;
    std::thread::spawn(move || {
        let Ok(runtime) = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
        else {
            return;
        };
        runtime.block_on(async {
            let Ok(listener) = TcpListener::from_std(listener) else {
                return;
            };
            let _ = if websocket {
                server.serve_ws(listener).await
            } else {
                server.serve_tcp(listener).await
            };
        });
    });
    Ok(address)
}

/// A 5.0 CONNECT (§3.1): Protocol Name "MQTT", Protocol Version 5, Clean
/// Start, Keep Alive 0, no properties, and a client identifier of the one
/// character `client_id`.
pub fn connect(client_id: u8) -> Vec<u8> {
    vec![
        0x10, 0x0e, 0x00, 0x04, b'M', b'Q', b'T', b'T', 0x05, 0x02, 0x00, 0x00, 0x00, 0x00, 0x01,
        client_id,
    ]
}

/// The peak resident set size of this process ("high water mark") in KiB.
pub fn peak_resident_kib() -> Result<u64, TestError> {
    let status = std::fs::read_to_string("/proc/self/status")?;
    let line = status
        .lines()
        .find(|line| line.starts_with("VmHWM:"))
        .ok_or("/proc/self/status has no VmHWM line")?;
    let kib = line
        .split_whitespace()
        .nth(1)
        .ok_or("VmHWM without a value")?;
    Ok(kib.parse()?)
}

/// Check that the peak resident memory of the process is now no more than
/// `allowed_kib` above `before_kib`; `what` names what happened in between.
pub fn grew_by_at_most(allowed_kib: u64, before_kib: u64, what: &str) -> TestResult {
    let after_kib = peak_resident_kib()?;
    let growth = after_kib.saturating_sub(before_kib);
    println!("{what}: the peak resident memory grew by {growth} KiB");
    assert!(
        growth <= allowed_kib,
        "{what}: the peak resident memory grew by {growth} KiB (from {before_kib} to \
         {after_kib}), more than {allowed_kib} KiB"
    );
    Ok(())
}
