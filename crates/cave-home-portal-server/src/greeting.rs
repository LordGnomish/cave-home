// SPDX-License-Identifier: Apache-2.0
//! The beginning of a connection: whether it is an encrypted one.
//!
//! A browser that wants HTTPS begins with a TLS handshake, whose first byte is 22
//! (RFC 8446, section 5.1). No method of a request begins with that.

use crate::limits::TIME_FOR_A_HEAD;
use crate::portal::Ending;
use tokio::net::TcpStream;
use tokio::time::timeout;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::server::TlsStream;

const HANDSHAKE: u8 = 22;

/// A connection that has begun.
pub enum Greeted {
    Plain(TcpStream),
    Encrypted(Box<TlsStream<TcpStream>>),
}

/// Wait for the beginning of `stream`, and agree on the encryption if it wants one.
/// `None` if nothing has come of it within [`TIME_FOR_A_HEAD`], or the Portal is
/// `closing`. Without an `acceptor` every connection is taken for a plain one.
pub async fn greet(
    stream: TcpStream,
    acceptor: Option<TlsAcceptor>,
    closing: &mut Ending,
) -> Option<Greeted> {
    let Some(acceptor) = acceptor else {
        return Some(Greeted::Plain(stream));
    };
    let greeted = async {
        let mut first = [0];
        // Nothing at all is a browser that has left.
        if stream.peek(&mut first).await.ok()? == 0 {
            return None;
        }
        if first != [HANDSHAKE] {
            return Some(Greeted::Plain(stream));
        }
        // Whoever cannot agree with the hub is told so by rustls.
        let encrypted = acceptor.accept(stream).await.ok()?;
        Some(Greeted::Encrypted(Box::new(encrypted)))
    };
    tokio::select! {
        biased;
        () = closing.begins() => None,
        greeted = timeout(TIME_FOR_A_HEAD, greeted) => greeted.ok().flatten(),
    }
}
