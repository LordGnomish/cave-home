// SPDX-License-Identifier: Apache-2.0
//! One question to a bridge and its answer, over HTTP.
//!
//! Every question has a time and every answer a size. Nothing here starts a
//! task: whoever drops one of these futures has closed the connection. No error
//! has the question in it, because that is signed.

use http_body_util::{BodyExt, Empty, Limited};
use hyper::Request;
use hyper::body::Bytes;
use hyper::client::conn::http1;
use hyper::header::{CONNECTION, HOST};
use hyper_util::rt::TokioIo;
use std::net::IpAddr;
use std::pin::pin;
use std::time::Duration;
use tokio::net::{TcpStream, lookup_host};
use tokio::time::timeout;

/// The most a bridge says at once. A lock takes half a KiB of it.
const LONGEST_ANSWER: usize = 256 * 1024;

/// The most there can be before the answer itself.
const HEAD: usize = 16 * 1024;

/// Where a bridge is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Address {
    pub host: String,
    pub port: u16,
}

/// Why there is no answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoAnswer {
    /// The address is outside of the network of the home. Nothing was asked.
    Elsewhere,
    /// Nobody is there. Nothing was asked.
    Nobody,
    /// The question is out, and no answer has come, or half of one.
    Silence,
}

/// An answer, and what it says about the way.
pub struct Answered {
    pub status: u16,
    pub body: Bytes,
    /// The address of this computer that the bridge sees.
    pub from: IpAddr,
}

/// A connection to a bridge that has not been asked anything yet.
pub struct Connection {
    stream: TcpStream,
    /// The bridge as it is called in a question.
    host: String,
    from: IpAddr,
}

impl Connection {
    /// Reach what is at `address`.
    pub async fn to(address: &Address, within: Duration) -> Result<Self, NoAnswer> {
        let stream = timeout(within, connect(address))
            .await
            .unwrap_or(Err(NoAnswer::Nobody))?;
        let from = stream.local_addr().map_err(|_| NoAnswer::Nobody)?.ip();
        let host = format!("{}:{}", address.host, address.port);
        Ok(Self { stream, host, from })
    }

    /// Ask for `path`, which has everything in it.
    pub async fn get(self, path: &str, within: Duration) -> Result<Answered, NoAnswer> {
        let (status, body) = timeout(within, exchange(self.stream, &self.host, path))
            .await
            .unwrap_or(Err(NoAnswer::Silence))?;
        let from = self.from;
        Ok(Answered { status, body, from })
    }
}

async fn connect(address: &Address) -> Result<TcpStream, NoAnswer> {
    let found = lookup_host((address.host.as_str(), address.port)).await;
    let mut why = NoAnswer::Nobody;
    for place in found.map_err(|_| NoAnswer::Nobody)? {
        if !is_at_home(place.ip()) {
            why = NoAnswer::Elsewhere;
            continue;
        }
        if let Ok(stream) = TcpStream::connect(place).await {
            // A command is small and is to go out at once.
            let _ = stream.set_nodelay(true);
            return Ok(stream);
        }
        why = NoAnswer::Nobody;
    }
    Err(why)
}

/// Whether `ip` is an address that only the network of a home uses. What goes to
/// a bridge can be read by everybody on the way.
const fn is_at_home(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => ip.is_private() || ip.is_loopback() || ip.is_link_local(),
        IpAddr::V6(ip) => ip.is_loopback() || ip.is_unique_local() || ip.is_unicast_link_local(),
    }
}

async fn exchange(stream: TcpStream, host: &str, path: &str) -> Result<(u16, Bytes), NoAnswer> {
    let request = Request::get(path)
        .header(HOST, host)
        .header(CONNECTION, "close")
        .body(Empty::<Bytes>::new())
        .map_err(|_| NoAnswer::Nobody)?;
    let (mut sender, connection) = http1::Builder::new()
        .max_buf_size(HEAD)
        .handshake(TokioIo::new(stream))
        .await
        .map_err(|_| NoAnswer::Nobody)?;
    let answer = async {
        let answer = sender.send_request(request).await;
        let answer = answer.map_err(|_| NoAnswer::Silence)?;
        let status = answer.status().as_u16();
        let body = Limited::new(answer.into_body(), LONGEST_ANSWER);
        // Too much of it, or it ends in the middle.
        let body = body.collect().await.map_err(|_| NoAnswer::Silence)?;
        Ok((status, body.to_bytes()))
    };
    let mut answer = pin!(answer);
    tokio::select! {
        biased;
        answer = &mut answer => answer,
        // The connection has ended. What has come before is still there.
        _ = connection => answer.await,
    }
}

/// `text` as a value in a question: everything but letters and digits as `%` and
/// two digits.
pub fn encoded(text: &str) -> String {
    let mut encoded = String::new();
    for byte in text.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(char::from(byte));
        } else {
            encoded.push('%');
            encoded.push_str(&crate::home::words::hex(&[byte]).to_uppercase());
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_addresses_of_a_home_are_asked() -> Result<(), std::net::AddrParseError> {
        for (ip, expected) in [
            ("127.0.0.1", true),
            ("10.1.2.3", true),
            ("172.16.0.9", true),
            ("192.168.7.7", true),
            ("169.254.1.1", true),
            ("192.0.2.10", false),
            ("::1", true),
            ("fd00::9", true),
            ("fe80::9", true),
            ("2001:db8::9", false),
        ] {
            assert_eq!(is_at_home(ip.parse()?), expected, "{ip}");
        }
        Ok(())
    }

    #[test]
    fn an_address_is_written_as_a_value() {
        assert_eq!(
            encoded("http://192.0.2.5:8123/nuki"),
            "http%3A%2F%2F192.0.2.5%3A8123%2Fnuki"
        );
    }
}
