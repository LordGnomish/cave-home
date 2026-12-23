// SPDX-License-Identifier: Apache-2.0
//! Ports that are free for a program a test starts.

use std::io::{Error, ErrorKind};
use std::net::{IpAddr, TcpStream};
use std::sync::atomic::{AtomicU16, Ordering};

/// The next one to look at. The system gives those from 32768 on to whoever
/// asks for any.
static NEXT: AtomicU16 = AtomicU16::new(20_000);

/// A port on `address`, an address that this test has for itself, on which
/// nobody listens. No two calls return the same one.
///
/// It knocks instead of opening the port: a program that another test starts at
/// that moment would inherit the open port, and have it for a while after it
/// was let go here.
pub fn free_port(address: IpAddr) -> std::io::Result<u16> {
    for _ in 0..1000 {
        let port = NEXT.fetch_add(1, Ordering::Relaxed);
        match TcpStream::connect((address, port)) {
            Ok(_) => {}
            Err(error) if error.kind() == ErrorKind::ConnectionRefused => return Ok(port),
            Err(error) => return Err(error),
        }
    }
    Err(Error::other("every port is taken"))
}
