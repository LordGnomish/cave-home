// SPDX-License-Identifier: Apache-2.0
//! A small HTTP client that sends the bytes a test gives it.

use crate::support::{TestError, TestResult, within};
use std::io::ErrorKind;
use std::net::{IpAddr, SocketAddr};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpSocket, TcpStream};

/// The answer to a request.
#[derive(Debug)]
pub struct Answer {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    /// Empty where only the head was read.
    pub body: String,
}

impl Answer {
    /// The value of the header `name`, which must be there once at most.
    pub fn header(&self, name: &str) -> Option<&str> {
        let of_this_name = |(header, _): &&(String, String)| header.eq_ignore_ascii_case(name);
        let mut values = self.headers.iter().filter(of_this_name);
        let value = values.next().map(|(_, value)| value.as_str());
        assert!(values.next().is_none(), "{name} is there twice");
        value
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
        Self::connect_from(address.ip(), address).await
    }

    /// Connect as the computer with the address `from`, one of 127.0.0.0/8.
    pub async fn connect_from(from: IpAddr, address: SocketAddr) -> Result<Self, TestError> {
        let socket = TcpSocket::new_v4()?;
        socket.bind(SocketAddr::new(from, 0))?;
        Ok(Self {
            stream: within("a connection", socket.connect(address)).await??,
            read: Vec::new(),
        })
    }

    /// [`Self::connect`] as somebody who takes few bytes before reading them.
    pub async fn connect_with_little_room(address: SocketAddr) -> Result<Self, TestError> {
        let socket = TcpSocket::new_v4()?;
        socket.set_recv_buffer_size(4096)?;
        socket.bind(SocketAddr::new(address.ip(), 0))?;
        Ok(Self {
            stream: within("a connection", socket.connect(address)).await??,
            read: Vec::new(),
        })
    }

    pub async fn send(&mut self, bytes: impl AsRef<[u8]>) -> TestResult {
        Ok(within("sending", self.stream.write_all(bytes.as_ref())).await??)
    }

    /// Say that nothing more will be sent.
    pub async fn is_done(&mut self) -> TestResult {
        Ok(within("the end of sending", self.stream.shutdown()).await??)
    }

    /// Wait for more bytes. `false`: there are none any more.
    async fn more(&mut self) -> Result<bool, TestError> {
        let mut bytes = vec![0; 64 * 1024];
        let count = match within("an answer", self.stream.read(&mut bytes)).await? {
            Ok(count) => count,
            // The other side did not want what was still on its way.
            Err(error) if error.kind() == ErrorKind::ConnectionReset => 0,
            Err(error) => return Err(error.into()),
        };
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
}
