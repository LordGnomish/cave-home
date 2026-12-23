// SPDX-License-Identifier: Apache-2.0
//! A small HTTP client that sends the bytes a test gives it, and a browser on
//! top of it, as far as the Portal can tell it from one.

use crate::support::{TestError, TestResult, within};
use std::collections::BTreeMap;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};

/// The address a client has unless a test gives it another one.
pub const THIS_COMPUTER: IpAddr = IpAddr::V4(Ipv4Addr::LOCALHOST);

/// The answer to a request. Without the body where only its head was read.
#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Answer {
    /// The value of the header `name`, which must be there once at most.
    pub fn header(&self, name: &str) -> Option<&str> {
        let mut values = self
            .headers
            .iter()
            .filter(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str());
        let value = values.next();
        assert_eq!(values.next(), None, "{name} is there twice");
        value
    }

    /// The form token on a page.
    pub fn token(&self) -> Result<String, TestError> {
        let start = "name=\"token\" value=\"";
        let (_, rest) = self.body.split_once(start).ok_or("no form on the page")?;
        let (token, _) = rest.split_once('"').ok_or("no end of the token")?;
        Ok(token.to_owned())
    }

    /// Where a `303 See Other` leads to.
    pub fn leads_to(&self) -> Option<&str> {
        (self.status == 303)
            .then(|| self.header("location"))
            .flatten()
    }
}

/// One connection.
pub struct Client {
    stream: TcpStream,
    /// What has arrived and has not been looked at.
    read: Vec<u8>,
}

impl Client {
    pub async fn connect(address: SocketAddr) -> Result<Self, TestError> {
        Self::connect_from(THIS_COMPUTER, address).await
    }

    /// Connect as the computer with the address `from`, one of 127.0.0.0/8.
    pub async fn connect_from(from: IpAddr, address: SocketAddr) -> Result<Self, TestError> {
        Self::connect_with(TcpSocket::new_v4()?, from, address).await
    }

    /// Connect as a computer that takes a few KB and no more while nobody
    /// reads them.
    pub async fn connect_with_little_room(address: SocketAddr) -> Result<Self, TestError> {
        let socket = TcpSocket::new_v4()?;
        socket.set_recv_buffer_size(4096)?;
        Self::connect_with(socket, THIS_COMPUTER, address).await
    }

    async fn connect_with(
        socket: TcpSocket,
        from: IpAddr,
        address: SocketAddr,
    ) -> Result<Self, TestError> {
        socket.bind(SocketAddr::new(from, 0))?;
        Ok(Self {
            stream: within(socket.connect(address)).await??,
            read: Vec::new(),
        })
    }

    pub async fn send(&mut self, bytes: impl AsRef<[u8]>) -> TestResult {
        within(self.stream.write_all(bytes.as_ref())).await??;
        Ok(())
    }

    /// Send `bytes` and close the connection, before anybody else on this
    /// thread can do anything.
    pub fn send_and_leave(self, bytes: impl AsRef<[u8]>) -> TestResult {
        let bytes = bytes.as_ref();
        let sent = self.stream.try_write(bytes)?;
        (sent == bytes.len())
            .then_some(())
            .ok_or_else(|| "there was no room for all of it".into())
    }

    /// Wait for more bytes. `false`: there are none any more.
    async fn more(&mut self) -> Result<bool, TestError> {
        let mut bytes = vec![0; 16 * 1024];
        let count = within(self.stream.read(&mut bytes)).await??;
        self.read.extend_from_slice(&bytes[..count]);
        Ok(count > 0)
    }

    /// What there is up to and without `end`.
    async fn until(&mut self, end: &[u8]) -> Result<Vec<u8>, TestError> {
        loop {
            if let Some(at) = self.read.windows(end.len()).position(|part| part == end) {
                let part: Vec<u8> = self.read.drain(..at + end.len()).collect();
                return Ok(part[..at].to_vec());
            }
            if !self.more().await? {
                let read = String::from_utf8_lossy(&self.read);
                return Err(format!("the connection ended after {read:?}").into());
            }
        }
    }

    /// The next `count` bytes.
    async fn exactly(&mut self, count: usize) -> Result<Vec<u8>, TestError> {
        while self.read.len() < count {
            if !self.more().await? {
                return Err("the connection ended in the middle of a body".into());
            }
        }
        Ok(self.read.drain(..count).collect())
    }

    /// The head of the next answer.
    pub async fn head(&mut self) -> Result<Answer, TestError> {
        let head = String::from_utf8(self.until(b"\r\n\r\n").await?)?;
        let mut lines = head.split("\r\n");
        let first = lines.next().ok_or("an empty head")?;
        let status = first
            .strip_prefix("HTTP/1.1 ")
            .and_then(|rest| rest.get(..3))
            .ok_or_else(|| format!("no answer: {first:?}"))?
            .parse()?;
        let headers = lines
            .map(|line| line.split_once(": "))
            .map(|pair| pair.map(|(name, value)| (name.to_owned(), value.to_owned())))
            .collect::<Option<_>>()
            .ok_or("a header without a value")?;
        Ok(Answer {
            status,
            headers,
            body: String::new(),
        })
    }

    /// The next answer, with its body.
    pub async fn answer(&mut self) -> Result<Answer, TestError> {
        let mut answer = self.head().await?;
        let length = answer.header("content-length").ok_or("no length")?;
        let body = self.exactly(length.parse()?).await?;
        answer.body = String::from_utf8(body)?;
        Ok(answer)
    }

    /// The next part of a body that comes in parts, `None` at its end
    /// (RFC 9112, section 7.1).
    pub async fn part(&mut self) -> Result<Option<String>, TestError> {
        let length = String::from_utf8(self.until(b"\r\n").await?)?;
        let part = self.exactly(usize::from_str_radix(&length, 16)?).await?;
        self.until(b"\r\n").await?;
        Ok(if part.is_empty() {
            None
        } else {
            Some(String::from_utf8(part)?)
        })
    }

    /// Wait until the other side closes the connection, and return what came
    /// before that.
    pub async fn rest(&mut self) -> Result<String, TestError> {
        while self.more().await? {}
        Ok(String::from_utf8(std::mem::take(&mut self.read))?)
    }

    /// Whether anything has arrived by now.
    pub fn has_heard(&mut self) -> Result<bool, TestError> {
        let mut bytes = [0; 1024];
        match self.stream.try_read(&mut bytes) {
            Ok(count) => {
                self.read.extend_from_slice(&bytes[..count]);
                Ok(true)
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                Ok(!self.read.is_empty())
            }
            Err(error) => Err(error.into()),
        }
    }
}

/// Somebody's browser: it knows its language, keeps its cookies and says where
/// a form comes from. It follows nothing by itself.
#[derive(Clone)]
pub struct Browser {
    address: SocketAddr,
    pub from: IpAddr,
    language: &'static str,
    pub cookies: BTreeMap<String, String>,
    /// The address each of them is for, with everything below it.
    paths: BTreeMap<String, String>,
}

impl Browser {
    pub const fn new(address: SocketAddr, language: &'static str) -> Self {
        Self {
            address,
            from: THIS_COMPUTER,
            language,
            cookies: BTreeMap::new(),
            paths: BTreeMap::new(),
        }
    }

    /// The first line of a request and the headers a browser always sends.
    pub fn head(&self, line: &str) -> String {
        let mut head = format!(
            "{line} HTTP/1.1\r\nHost: {}\r\nAccept-Language: {}\r\n",
            self.address, self.language
        );
        let address = line.split(' ').nth(1).unwrap_or_default();
        let is_for = |path: &String| address.starts_with(path.as_str());
        let cookies: Vec<String> = self
            .cookies
            .iter()
            .filter(|(name, _)| self.paths.get(*name).is_none_or(is_for))
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        if !cookies.is_empty() {
            head = format!("{head}Cookie: {}\r\n", cookies.join("; "));
        }
        head
    }

    /// Do what `answer` says about cookies.
    pub fn keep_cookies_of(&mut self, answer: &Answer) -> TestResult {
        let headers = answer.headers.iter();
        for (_, cookie) in headers.filter(|(name, _)| name == "set-cookie") {
            let mut parts = cookie.split("; ");
            let (name, value) = parts
                .next()
                .and_then(|pair| pair.split_once('='))
                .ok_or("a cookie without a value")?;
            self.cookies.insert(name.to_owned(), value.to_owned());
            for attribute in parts {
                if let Some(path) = attribute.strip_prefix("Path=") {
                    self.paths.insert(name.to_owned(), path.to_owned());
                }
                if attribute == "Max-Age=0" {
                    self.cookies.remove(name);
                }
            }
        }
        Ok(())
    }

    /// A form with these fields, sent from the page `origin`.
    pub fn form(&self, path: &str, origin: &str, fields: &[(&str, &str)]) -> String {
        let fields: Vec<String> = fields
            .iter()
            .map(|(name, value)| format!("{name}={}", encoded(value)))
            .collect();
        let body = fields.join("&");
        format!(
            "{}Origin: {origin}\r\nContent-Type: application/x-www-form-urlencoded\r\n\
             Content-Length: {}\r\n\r\n{body}",
            self.head(&format!("POST {path}")),
            body.len()
        )
    }

    /// Send `request` on a connection of its own and keep the cookies that
    /// come back.
    pub async fn ask(&mut self, request: &str) -> Result<Answer, TestError> {
        let mut client = Client::connect_from(self.from, self.address).await?;
        client.send(request).await?;
        let answer = client.answer().await?;
        self.keep_cookies_of(&answer)?;
        Ok(answer)
    }

    pub async fn get(&mut self, path: &str) -> Result<Answer, TestError> {
        let request = self.head(&format!("GET {path}")) + "\r\n";
        self.ask(&request).await
    }

    /// Send a form from a page of the home itself.
    pub async fn post(&mut self, path: &str, fields: &[(&str, &str)]) -> Result<Answer, TestError> {
        let origin = format!("http://{}", self.address);
        let request = self.form(path, &origin, fields);
        self.ask(&request).await
    }

    /// [`post`](Self::post) without the script: the browser sends the form by
    /// itself and shows the answer, so it asks for a page.
    pub async fn submit(
        &mut self,
        path: &str,
        fields: &[(&str, &str)],
    ) -> Result<Answer, TestError> {
        let origin = format!("http://{}", self.address);
        let request = for_a_page(&self.form(path, &origin, fields));
        self.ask(&request).await
    }

    /// Open the page for signing in, and send its form with this name and this
    /// password. Whoever is in already is led home, and does it from there.
    pub async fn try_to_sign_in(
        &mut self,
        name: &str,
        password: &str,
    ) -> Result<Answer, TestError> {
        let mut page = self.get("/sign-in").await?;
        if page.leads_to() == Some("/") {
            page = self.get("/").await?;
        }
        let token = page.token()?;
        let fields = [("token", &*token), ("name", name), ("password", password)];
        self.post("/sign-in", &fields).await
    }
}

/// `request` as a browser sends it when it will show the answer (WHATWG Fetch,
/// "fetching", the document `Accept` header value). A script asks for
/// anything, `*/*`.
pub fn for_a_page(request: &str) -> String {
    let accept = "Accept: text/html,application/xhtml+xml,application/xml;q=0.9,*/*;q=0.8";
    request.replacen("\r\n", &format!("\r\n{accept}\r\n"), 1)
}

/// `text` as a browser puts it into a form (WHATWG URL,
/// "application/x-www-form-urlencoded").
fn encoded(text: &str) -> String {
    let mut encoded = String::new();
    for byte in text.bytes() {
        match byte {
            b' ' => encoded.push('+'),
            b'*' | b'-' | b'.' | b'_' => encoded.push(char::from(byte)),
            byte if byte.is_ascii_alphanumeric() => encoded.push(char::from(byte)),
            byte => {
                encoded.push('%');
                for digit in [byte >> 4, byte & 15] {
                    let digit = char::from_digit(u32::from(digit), 16).unwrap_or('0');
                    encoded.push(digit.to_ascii_uppercase());
                }
            }
        }
    }
    encoded
}
