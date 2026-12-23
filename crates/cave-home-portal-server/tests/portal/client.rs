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
        let socket = TcpSocket::new_v4()?;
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
pub struct Browser {
    address: SocketAddr,
    from: IpAddr,
    language: &'static str,
    pub cookies: BTreeMap<String, String>,
}

impl Browser {
    pub const fn new(address: SocketAddr, language: &'static str) -> Self {
        Self {
            address,
            from: THIS_COMPUTER,
            language,
            cookies: BTreeMap::new(),
        }
    }

    /// The head of a request with this first line, up to its last header.
    fn head(&self, line: &str) -> String {
        let mut head = format!(
            "{line} HTTP/1.1\r\nHost: {}\r\nAccept-Language: {}\r\n",
            self.address, self.language
        );
        if !self.cookies.is_empty() {
            let cookies = self.cookies.iter();
            let cookies: Vec<String> = cookies
                .map(|(name, value)| format!("{name}={value}"))
                .collect();
            head = format!("{head}Cookie: {}\r\n", cookies.join("; "));
        }
        head
    }

    async fn ask(&mut self, request: &str) -> Result<Answer, TestError> {
        let mut client = Client::connect_from(self.from, self.address).await?;
        client.send(request).await?;
        let answer = client.answer().await?;
        self.keep_cookies(&answer);
        Ok(answer)
    }

    fn keep_cookies(&mut self, answer: &Answer) {
        for (name, value) in &answer.headers {
            if name.eq_ignore_ascii_case("set-cookie") {
                let cookie = value
                    .split(';')
                    .next()
                    .and_then(|pair| pair.split_once('='));
                if let Some((name, value)) = cookie {
                    self.cookies.insert(name.to_owned(), value.to_owned());
                }
            }
        }
    }

    pub async fn get(&mut self, path: &str) -> Result<Answer, TestError> {
        let request = self.head(&format!("GET {path}")) + "\r\n";
        self.ask(&request).await
    }
}
