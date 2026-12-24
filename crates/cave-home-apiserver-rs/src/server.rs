// SPDX-License-Identifier: Apache-2.0
//! The blocking socket loop that binds the [`crate::handler::ApiServer`] to a
//! real TCP listener — the transport's outermost layer.
//!
//! Behavioural reference: the HTTP/1.1 connection lifecycle (read one request,
//! dispatch, write one response, close). This is a std-only,
//! thread-per-connection server: no async runtime and no external HTTP/TLS
//! crate. The connection handler ([`serve_stream`]) is generic over any
//! `Read + Write`, so a rustls `StreamOwned` (TLS termination) or an h2 framer
//! slots in front of it without touching the handler chain — TLS itself is
//! deferred (see `parity.manifest.toml`). HTTP keep-alive is also deferred: each
//! connection serves exactly one request and then closes (`Connection: close`).

use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, ToSocketAddrs};
use std::sync::{Arc, Mutex};

use crate::handler::ApiServer;
use crate::http::Request;

fn to_io<E: std::fmt::Display>(e: E) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, e.to_string())
}

fn find_subsequence(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn content_length(req: &Request) -> usize {
    req.headers
        .get("content-length")
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(0)
}

/// Read one complete HTTP/1.1 request from `stream`: the header block (to the
/// blank line) and then exactly `Content-Length` body bytes.
///
/// Returns `Ok(None)` on a clean EOF before any bytes arrive (peer closed
/// without a request).
///
/// # Errors
/// `UnexpectedEof` if the stream ends mid-message, or `InvalidData` if the bytes
/// do not parse as a request.
pub fn read_request<R: Read>(stream: &mut R) -> io::Result<Option<Request>> {
    let mut buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 2048];

    let header_end = loop {
        if let Some(p) = find_subsequence(&buf, b"\r\n\r\n") {
            break p + 4;
        }
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            if buf.is_empty() {
                return Ok(None);
            }
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "connection closed before request headers completed",
            ));
        }
        buf.extend_from_slice(&tmp[..n]);
    };

    // Parse the head to learn the body length, then read the rest of the body.
    let head = Request::parse(&buf[..header_end]).map_err(to_io)?;
    let want = header_end + content_length(&head);
    while buf.len() < want {
        let n = stream.read(&mut tmp)?;
        if n == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "connection closed before request body completed",
            ));
        }
        buf.extend_from_slice(&tmp[..n]);
    }

    Ok(Some(Request::parse(&buf[..want]).map_err(to_io)?))
}

/// Serve exactly one request on `stream`: read it, run the handler under the
/// shared lock, write the response (with `Connection: close`), and flush.
///
/// A peer that closes without sending a request is a no-op.
///
/// # Errors
/// I/O errors from the underlying stream.
pub fn serve_stream<S: Read + Write>(stream: &mut S, app: &Mutex<ApiServer>) -> io::Result<()> {
    let Some(req) = read_request(stream)? else {
        return Ok(());
    };
    let mut resp = {
        // A poisoned lock still holds a valid server; recover and continue.
        let mut guard = app
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.handle(&req)
    };
    resp.headers.insert("connection", "close");
    stream.write_all(&resp.to_bytes())?;
    stream.flush()
}

/// A blocking, thread-per-connection HTTP server bound to a TCP port.
pub struct Server {
    listener: TcpListener,
    app: Arc<Mutex<ApiServer>>,
}

impl Server {
    /// Bind to `addr` (use port `0` for an ephemeral port) wrapping a shared
    /// [`ApiServer`].
    ///
    /// # Errors
    /// Any bind error from the OS.
    pub fn bind(addr: impl ToSocketAddrs, app: Arc<Mutex<ApiServer>>) -> io::Result<Self> {
        Ok(Self {
            listener: TcpListener::bind(addr)?,
            app,
        })
    }

    /// The bound local address (resolves the ephemeral port).
    ///
    /// # Errors
    /// If the socket address cannot be read.
    pub fn local_addr(&self) -> io::Result<SocketAddr> {
        self.listener.local_addr()
    }

    /// Accept and fully serve a single connection (one request). Used by tests
    /// and by callers that drive their own accept cadence.
    ///
    /// # Errors
    /// Accept or per-connection I/O errors.
    pub fn serve_once(&self) -> io::Result<()> {
        let (mut stream, _peer) = self.listener.accept()?;
        serve_stream(&mut stream, &self.app)
    }

    /// Run the accept loop forever, serving each connection on the calling
    /// thread. Per-connection errors are swallowed so one bad client cannot stop
    /// the server.
    ///
    /// # Errors
    /// A fatal accept error.
    pub fn run(&self) -> io::Result<()> {
        for conn in self.listener.incoming() {
            let mut stream = conn?;
            let _ = serve_stream(&mut stream, &self.app);
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;
    use std::net::TcpStream;

    type TestResult<T = ()> = Result<T, Box<dyn std::error::Error>>;

    /// An in-memory duplex stream: reads drain `input`, writes accumulate in
    /// `output`. Lets us exercise [`serve_stream`] without a socket.
    struct MockStream {
        input: Cursor<Vec<u8>>,
        output: Vec<u8>,
    }

    impl Read for MockStream {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            self.input.read(buf)
        }
    }
    impl Write for MockStream {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            self.output.extend_from_slice(buf);
            Ok(buf.len())
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn read_request_parses_buffered_message() -> TestResult {
        let raw =
            b"POST /api/v1/namespaces/default/pods HTTP/1.1\r\ncontent-length: 5\r\n\r\nhello";
        let mut cur = Cursor::new(raw.to_vec());
        let req = read_request(&mut cur)?.ok_or("no request was read")?;
        assert_eq!(req.path(), "/api/v1/namespaces/default/pods");
        assert_eq!(req.body, b"hello");
        Ok(())
    }

    #[test]
    fn read_request_clean_eof_is_none() -> TestResult {
        let mut cur = Cursor::new(Vec::new());
        assert!(read_request(&mut cur)?.is_none());
        Ok(())
    }

    #[test]
    fn serve_stream_writes_handler_response() -> TestResult {
        let app = Mutex::new(ApiServer::new());
        let raw = b"GET /healthz HTTP/1.1\r\n\r\n";
        let mut stream = MockStream {
            input: Cursor::new(raw.to_vec()),
            output: Vec::new(),
        };
        serve_stream(&mut stream, &app)?;
        let text = String::from_utf8(stream.output)?;
        assert!(text.starts_with("HTTP/1.1 200 OK\r\n"));
        assert!(text.to_ascii_lowercase().contains("connection: close"));
        assert!(text.ends_with("ok"));
        Ok(())
    }

    // --- real TCP integration: a kubectl-style REST session -----------------

    /// Open a fresh connection, send `raw`, and read the whole response to EOF.
    fn http_call(addr: SocketAddr, raw: &str) -> io::Result<String> {
        let mut conn = TcpStream::connect(addr)?;
        conn.write_all(raw.as_bytes())?;
        conn.flush()?;
        let mut resp = Vec::new();
        conn.read_to_end(&mut resp)?;
        Ok(String::from_utf8_lossy(&resp).into_owned())
    }

    fn get(path: &str) -> String {
        format!("GET {path} HTTP/1.1\r\nhost: test\r\n\r\n")
    }

    fn post(path: &str, body: &str) -> String {
        format!(
            "POST {path} HTTP/1.1\r\nhost: test\r\ncontent-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        )
    }

    #[test]
    fn kubectl_style_rest_session_over_tcp() -> TestResult {
        let app = Arc::new(Mutex::new(ApiServer::new()));
        let server = Server::bind("127.0.0.1:0", app)?;
        let addr = server.local_addr()?;

        // Serve 5 connections (create, get, list, watch, delete) on a worker.
        let worker = std::thread::spawn(move || -> io::Result<()> {
            for _ in 0..5 {
                server.serve_once()?;
            }
            Ok(())
        });

        // 1. Create a pod (POST collection → 201).
        let pod =
            r#"{"apiVersion":"v1","kind":"Pod","metadata":{"name":"nginx","namespace":"default"}}"#;
        let created = http_call(addr, &post("/api/v1/namespaces/default/pods", pod))?;
        assert!(
            created.starts_with("HTTP/1.1 201 Created\r\n"),
            "create: {created}"
        );
        assert!(created.contains(r#""name":"nginx""#));
        assert!(created.contains(r#""resourceVersion":"1""#));

        // 2. Get it back (200).
        let got = http_call(addr, &get("/api/v1/namespaces/default/pods/nginx"))?;
        assert!(got.starts_with("HTTP/1.1 200 OK\r\n"), "get: {got}");
        assert!(got.contains(r#""name":"nginx""#));

        // 3. List the collection (200, PodList).
        let listed = http_call(addr, &get("/api/v1/namespaces/default/pods"))?;
        assert!(listed.contains(r#""kind":"PodList""#), "list: {listed}");

        // 4. Watch the collection from rv 0 (chunked stream with an ADDED event).
        let watched = http_call(
            addr,
            &get("/api/v1/namespaces/default/pods?watch=true&resourceVersion=0"),
        )?;
        assert!(
            watched.contains("transfer-encoding: chunked"),
            "watch head: {watched}"
        );
        assert!(
            watched.contains(r#""type":"ADDED""#),
            "watch body: {watched}"
        );
        assert!(
            watched.trim_end().ends_with('0'),
            "watch terminator: {watched:?}"
        );

        // 5. Delete it (200).
        let deleted = http_call(
            addr,
            "DELETE /api/v1/namespaces/default/pods/nginx HTTP/1.1\r\nhost: test\r\n\r\n",
        )?;
        assert!(
            deleted.starts_with("HTTP/1.1 200 OK\r\n"),
            "delete: {deleted}"
        );

        worker.join().map_err(|_| "the server thread panicked")??;
        Ok(())
    }

    // --- pinned accept loop ---------------------------------------------------

    /// Send `raw` on a fresh connection, half-close it, and read to EOF.
    fn exchange(addr: SocketAddr, raw: &[u8]) -> io::Result<Vec<u8>> {
        let mut conn = TcpStream::connect(addr)?;
        conn.write_all(raw)?;
        conn.shutdown(std::net::Shutdown::Write)?;
        let mut resp = Vec::new();
        conn.read_to_end(&mut resp)?;
        Ok(resp)
    }

    #[test]
    fn run_keeps_serving_after_connections_that_fail() -> io::Result<()> {
        let app = Arc::new(Mutex::new(ApiServer::new()));
        let server = Server::bind("127.0.0.1:0", app)?;
        let addr = server.local_addr()?;
        // The accept loop only returns on a fatal accept error; the thread is
        // left behind and ends with the test process.
        std::thread::spawn(move || server.run());

        // A peer that closes without a request, and one whose request is cut
        // off mid-line: neither gets a response, neither stops the loop.
        assert_eq!(exchange(addr, b"")?, b"");
        assert_eq!(exchange(addr, b"GET /healthz HTT")?, b"");
        // A request that is not HTTP at all.
        assert_eq!(exchange(addr, b"nonsense\r\n\r\n")?, b"");

        let response = exchange(addr, b"GET /healthz HTTP/1.1\r\nhost: test\r\n\r\n")?;
        assert_eq!(
            String::from_utf8_lossy(&response),
            "HTTP/1.1 200 OK\r\ncontent-type: text/plain; charset=utf-8\r\nconnection: close\r\ncontent-length: 2\r\n\r\nok"
        );
        Ok(())
    }
}
