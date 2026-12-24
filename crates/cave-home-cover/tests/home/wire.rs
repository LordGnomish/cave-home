// SPDX-License-Identifier: Apache-2.0
//! HTTP as the devices of the tests speak it.

use std::io::{Error, ErrorKind, Result};
use tokio::io::{AsyncRead, AsyncReadExt as _, AsyncWrite, AsyncWriteExt as _};

/// The most a question may have.
const MOST: usize = 256 * 1024;

/// A question.
#[derive(Debug, Clone)]
pub struct Question {
    pub method: String,
    pub path: String,
    head: String,
    pub body: String,
}

impl Question {
    /// What stands behind `name` in its head.
    pub fn header(&self, name: &str) -> Option<&str> {
        self.head.lines().find_map(|line| {
            let (one, value) = line.split_once(':')?;
            one.eq_ignore_ascii_case(name).then(|| value.trim())
        })
    }
}

/// The next question, `None` when nobody asks any more. What has come of the
/// one after it stays in `buffer`.
pub async fn next<S: AsyncRead + Unpin>(
    stream: &mut S,
    buffer: &mut Vec<u8>,
) -> Result<Option<Question>> {
    let odd = || Error::from(ErrorKind::InvalidData);
    loop {
        let end = buffer.windows(4).position(|four| four == b"\r\n\r\n");
        if let Some(end) = end {
            let head = String::from_utf8_lossy(&buffer[..end]).into_owned();
            let mut first = head.lines().next().unwrap_or_default().split(' ');
            let mut word = || first.next().map(str::to_owned).ok_or_else(odd);
            let mut question = Question {
                method: word()?,
                path: word()?,
                head: head.clone(),
                body: String::new(),
            };
            let length = question.header("content-length").unwrap_or("0");
            let length: usize = length.parse().map_err(|_| odd())?;
            if buffer.len() >= end + 4 + length {
                let body = &buffer[end + 4..end + 4 + length];
                question.body = String::from_utf8_lossy(body).into_owned();
                buffer.drain(..end + 4 + length);
                return Ok(Some(question));
            }
        }
        if buffer.len() > MOST {
            return Err(odd());
        }
        if stream.read_buf(buffer).await? == 0 {
            return Ok(None);
        }
    }
}

/// Answer with `status` and `body`.
pub async fn answer<S: AsyncWrite + Unpin>(stream: &mut S, status: u16, body: &str) -> Result<()> {
    let length = body.len();
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {length}\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).await?;
    stream.write_all(body.as_bytes()).await?;
    stream.flush().await
}
