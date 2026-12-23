// SPDX-License-Identifier: Apache-2.0
//! An address of its own on this computer for each test.

use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicU8, Ordering};

/// Tells the addresses of one test process apart.
static NUMBER: AtomicU8 = AtomicU8::new(1);

/// An address of this computer that nobody else uses at the moment. All of
/// 127.0.0.0/8 is this computer, and nearly everybody uses 127.0.0.1.
///
/// There, a port that is free now can be in use a moment later: each
/// connection that is opened on this computer takes one, and keeps it for a
/// while after its end. Here it stays free. So a test can say beforehand which
/// ports a home opens, and see afterwards that they are free again.
pub fn own_address() -> Ipv4Addr {
    let [.., high, low] = std::process::id().to_be_bytes();
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    Ipv4Addr::new(127, high | 0x80, low, number)
}
