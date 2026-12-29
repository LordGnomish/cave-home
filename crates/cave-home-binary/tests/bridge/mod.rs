// SPDX-License-Identifier: Apache-2.0
//! What a Hue bridge on this computer answers.

use serde_json::{Value, json};
use std::error::Error;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;

const KEY: &str = "example-key-of-this-test";

/// One that the bridge has made itself.
pub fn certificate() -> Result<TlsAcceptor, Box<dyn Error + Send + Sync>> {
    let key = rcgen::KeyPair::generate()?;
    let certificate = rcgen::CertificateParams::new(Vec::new())?.self_signed(&key)?;
    let key = PrivateKeyDer::try_from(key.serialize_der())?;
    let config = ServerConfig::builder_with_provider(cave_home_hue::tls::provider())
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![certificate.der().clone()], key)?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

/// Answer one connection as the bridge `id`. `asked` is how often it was asked
/// for a key.
pub async fn serve(
    socket: TcpStream,
    acceptor: TlsAcceptor,
    id: &str,
    asked: &AtomicUsize,
) -> Option<()> {
    let mut socket = acceptor.accept(socket).await.ok()?;
    let mut read = Vec::new();
    loop {
        while !is_whole(&read) {
            if socket.read_buf(&mut read).await.ok()? == 0 {
                return None;
            }
        }
        let request = String::from_utf8_lossy(&read).into_owned();
        read.clear();
        let knows = request.contains(KEY);
        let itself = json!({"id": "b", "type": "bridge", "bridge_id": id.to_lowercase()});
        let (status, body): (u16, Value) = if request.starts_with("GET /api/config ") {
            (200, json!({ "bridgeid": id }))
        } else if request.starts_with("POST /api ") {
            if asked.fetch_add(1, Ordering::SeqCst) == 0 {
                let error = json!({"type": 101, "description": "link button not pressed"});
                (200, json!([{ "error": error }]))
            } else {
                (200, json!([{"success": {"username": KEY}}]))
            }
        } else if knows && request.starts_with("GET /clip/v2/resource") {
            (200, json!({"errors": [], "data": [itself]}))
        } else {
            (403, Value::Null)
        };
        let body = body.to_string();
        let answer = format!(
            "HTTP/1.1 {status} Example\r\nContent-Length: {}\r\n\r\n{body}",
            body.len()
        );
        socket.write_all(answer.as_bytes()).await.ok()?;
        socket.flush().await.ok()?;
    }
}

/// Whether `read` is a request with all of its body.
fn is_whole(read: &[u8]) -> bool {
    let text = String::from_utf8_lossy(read).to_lowercase();
    let Some((head, body)) = text.split_once("\r\n\r\n") else {
        return false;
    };
    let length = head
        .lines()
        .find_map(|line| line.strip_prefix("content-length:"));
    let length = length.and_then(|length| length.trim().parse().ok());
    body.len() >= length.unwrap_or(0)
}
