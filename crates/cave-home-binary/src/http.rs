// SPDX-License-Identifier: Apache-2.0
//! A request to the home's own port and the answer to it, as
//! [`crate::apirest`] sees them.
//!
//! What they look like on the wire is up to hyper (`own_port`): the head line
//! by line, the length or the chunks of a body, an answer without one to
//! `HEAD`. Here it is about what they say.

use cave_home_apiserver_rs::status::Status;
use hyper::http::request::Parts;

/// A request that has arrived as a whole.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpRequest {
    /// The method as it was sent (`GET`, `POST`, …). Capital letters are
    /// another method (RFC 9110, section 9.1).
    pub method: String,
    /// The path, with its percent signs read ([`plain_path`]).
    pub path: String,
    /// The query without the leading `?` (empty if there is none), as it was
    /// sent.
    pub query: String,
    /// Header `(name, value)` pairs; names in small letters.
    pub headers: Vec<(String, String)>,
    /// The body (may be empty).
    pub body: Vec<u8>,
}

impl HttpRequest {
    /// The request with this `head` and this `body`. `None` if its path has no
    /// meaning here ([`plain_path`]).
    #[must_use]
    pub fn new(head: &Parts, body: Vec<u8>) -> Option<Self> {
        let headers = head.headers.iter().map(|(name, value)| {
            let value = String::from_utf8_lossy(value.as_bytes());
            (name.as_str().to_owned(), value.into_owned())
        });
        Some(Self {
            method: head.method.as_str().to_owned(),
            path: plain_path(head.uri.path())?,
            query: head.uri.query().unwrap_or_default().to_owned(),
            headers: headers.collect(),
            body,
        })
    }

    /// Case-insensitive header lookup.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        let lname = name.to_ascii_lowercase();
        self.headers
            .iter()
            .find(|(k, _)| *k == lname)
            .map(|(_, v)| v.as_str())
    }

    /// The first value of `key` in the query, as it was sent.
    #[must_use]
    pub fn query_value(&self, key: &str) -> Option<&str> {
        self.query.split('&').find_map(|pair| {
            let (name, value) = pair.split_once('=')?;
            (name == key).then_some(value)
        })
    }

    /// The first value of `key` in the query as a text, an empty one if there is
    /// only the name.
    ///
    /// # Errors
    /// `BadRequest` if it is none, or if the name of anything before it cannot be
    /// read: that could be the one.
    pub fn query_text(&self, key: &str) -> Result<Option<String>, Status> {
        let cannot = |what: &str| Status::bad_request(format!("{what} cannot be read"));
        for pair in self.query.split('&').filter(|pair| !pair.is_empty()) {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            let name = plain_text(name).ok_or_else(|| cannot("a name in the query"))?;
            if name == key {
                let value = plain_text(value);
                let value = value.ok_or_else(|| cannot(&format!("the value of `{key}`")))?;
                return Ok(Some(value));
            }
        }
        Ok(None)
    }
}

/// `text` as a form writes it: `+` is a blank, and percent signs stand for bytes
/// (URL, "application/x-www-form-urlencoded parsing"). `None` if that is no text.
fn plain_text(text: &str) -> Option<String> {
    let mut read = Vec::with_capacity(text.len());
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        read.push(match byte {
            b'%' => (digit(bytes.next()?)? << 4) | digit(bytes.next()?)?,
            b'+' => b' ',
            byte => byte,
        });
    }
    String::from_utf8(read).ok()
}

/// `path` with its percent signs read: `/he%61lthz` is `/healthz` (RFC 3986,
/// section 6.2.2.2).
///
/// `None` if somebody else could read it in another way: with `.` or `..` as
/// a part of it, or with a percent sign that stands for `/`, for a percent
/// sign, for no character or for none that can be seen. No object is called
/// like that (Kubernetes, "Object Names and IDs", path segment names).
#[must_use]
pub fn plain_path(path: &str) -> Option<String> {
    let parts = path.split('/').map(plain_part);
    Some(parts.collect::<Option<Vec<_>>>()?.join("/"))
}

/// What stands between two `/` of a path.
fn plain_part(part: &str) -> Option<String> {
    let mut read = Vec::with_capacity(part.len());
    let mut bytes = part.bytes();
    while let Some(byte) = bytes.next() {
        read.push(if byte == b'%' {
            (digit(bytes.next()?)? << 4) | digit(bytes.next()?)?
        } else {
            byte
        });
    }
    let name = String::from_utf8(read).ok()?;
    let is_plain = |c: char| !c.is_control() && c != '/' && c != '%';
    let is_name = name != "." && name != ".." && name.chars().all(is_plain);
    is_name.then_some(name)
}

/// The value of a hexadecimal digit.
fn digit(byte: u8) -> Option<u8> {
    char::from(byte).to_digit(16)?.try_into().ok()
}

/// A response to render back onto the socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HttpResponse {
    /// Status code (e.g. `200`).
    pub status: u16,
    /// Header `(name, value)` pairs, without those that say how long the body
    /// is and what becomes of the connection.
    pub headers: Vec<(String, String)>,
    /// Body bytes.
    pub body: Vec<u8>,
}

impl HttpResponse {
    /// A response with an explicit `Content-Type`.
    #[must_use]
    pub fn new(status: u16, content_type: &str, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            headers: vec![("Content-Type".to_string(), content_type.to_string())],
            body: body.into(),
        }
    }

    /// A JSON response (`application/json`).
    #[must_use]
    pub fn json(status: u16, body: impl Into<String>) -> Self {
        Self::new(status, "application/json", body.into().into_bytes())
    }

    /// A plain-text response (`text/plain; charset=utf-8`).
    #[must_use]
    pub fn text(status: u16, body: impl Into<String>) -> Self {
        Self::new(
            status,
            "text/plain; charset=utf-8",
            body.into().into_bytes(),
        )
    }

    /// The same response with one more header.
    #[must_use]
    pub fn with(mut self, name: &str, value: impl Into<String>) -> Self {
        self.headers.push((name.to_owned(), value.into()));
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hyper::Request;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    /// `method` for `target`, with one header and a body.
    fn req(
        method: &str,
        target: &str,
        (name, value): (&str, &str),
        body: &[u8],
    ) -> Result<HttpRequest, Box<dyn std::error::Error>> {
        let request = Request::builder().method(method).uri(target);
        let (head, ()) = request.header(name, value).body(())?.into_parts();
        Ok(HttpRequest::new(&head, body.to_vec()).ok_or("no path")?)
    }

    const HOST: (&str, &str) = ("Host", "x");

    #[test]
    fn parses_method_path_and_query() -> TestResult {
        let r = req("GET", "/api/v1/nodes?limit=5", HOST, b"")?;
        assert_eq!(r.method, "GET");
        assert_eq!(r.path, "/api/v1/nodes");
        assert_eq!(r.query, "limit=5");
        assert_eq!(r.body, b"");
        Ok(())
    }

    #[test]
    fn path_without_query_has_empty_query() -> TestResult {
        let r = req("GET", "/healthz", HOST, b"")?;
        assert_eq!(r.path, "/healthz");
        assert_eq!(r.query, "");
        Ok(())
    }

    #[test]
    fn header_lookup_is_case_insensitive() -> TestResult {
        let r = req("GET", "/", ("Content-Type", "application/json"), b"")?;
        assert_eq!(r.header("content-type"), Some("application/json"));
        assert_eq!(r.header("CONTENT-TYPE"), Some("application/json"));
        assert_eq!(r.header("missing"), None);
        Ok(())
    }

    #[test]
    fn a_request_has_its_body() -> TestResult {
        let r = req("POST", "/x", HOST, b"hello")?;
        assert_eq!(r.method, "POST");
        assert_eq!(r.body, b"hello");
        Ok(())
    }

    #[test]
    fn query_value_finds_the_first_one() -> TestResult {
        let r = req("GET", "/x?watch=true&resourceVersion=8&watch=no", HOST, b"")?;
        assert_eq!(r.query_value("resourceVersion"), Some("8"));
        assert_eq!(r.query_value("watch"), Some("true"));
        let r = req("GET", "/x?a=1&b=2", HOST, b"")?;
        assert_eq!(r.query_value("c"), None);
        Ok(())
    }

    #[test]
    fn a_path_is_read_in_one_way_or_not_at_all() {
        for (path, expected) in [
            ("/healthz", Some("/healthz")),
            ("/he%61lthz", Some("/healthz")),
            ("/a%2Db/c%3Ad", Some("/a-b/c:d")),
            ("/%c3%bc", Some("/ü")),
            ("/", Some("/")),
            ("//a/", Some("//a/")),
            // Dots are letters of a name, and no name alone.
            ("/kube-root-ca.crt/...", Some("/kube-root-ca.crt/...")),
            ("/a/./b", None),
            ("/a/../b", None),
            ("/a/%2e%2E/b", None),
            ("/a/..", None),
            // `/`, `%`, NUL, the end of a line, and half a letter.
            ("/a%2Fb", None),
            ("/a%2fb", None),
            ("/a%25", None),
            ("/a%00", None),
            ("/a%0A", None),
            ("/a%7f", None),
            ("/a%c3", None),
            // No hexadecimal number.
            ("/a%", None),
            ("/a%4", None),
            ("/a%4/", None),
            ("/a%g1", None),
            ("/a%+1", None),
        ] {
            assert_eq!(plain_path(path).as_deref(), expected, "{path}");
        }
    }

    #[test]
    fn a_response_has_the_headers_it_was_given() {
        let response = HttpResponse::json(405, "{}").with("Allow", "GET");
        assert_eq!(response.status, 405);
        let pair = |name: &str, value: &str| (name.to_owned(), value.to_owned());
        let expected = [
            pair("Content-Type", "application/json"),
            pair("Allow", "GET"),
        ];
        assert_eq!(response.headers, expected);
        assert_eq!(response.body, b"{}");
    }

    #[test]
    fn a_value_of_the_query_is_read_as_a_form_writes_it() -> TestResult {
        let r = req(
            "GET",
            "/x?a=b%3Dc+d%2C%C3%BC&bad=%zz&half=%c3&empty=",
            HOST,
            b"",
        )?;
        assert_eq!(r.query_text("a"), Ok(Some("b=c d,\u{fc}".to_owned())));
        assert_eq!(r.query_text("empty"), Ok(Some(String::new())));
        assert_eq!(r.query_text("none"), Ok(None));
        assert!(r.query_text("bad").is_err());
        assert!(r.query_text("half").is_err());
        Ok(())
    }
}
