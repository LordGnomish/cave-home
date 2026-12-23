// SPDX-License-Identifier: Apache-2.0
//! The way messages go to a device and come back, plain or encrypted.
//!
//! Plain, a message is a frame of [`crate::frame`]. Encrypted, everything is
//! in frames of another kind: `0x01`, the length in two bytes, and that many
//! bytes. The first frame of the device says who it is, then the two make the
//! keys of this connection out of the key both of them have (the handshake
//! `NNpsk0` of the [Noise protocol](https://noiseprotocol.org/noise.html)),
//! and after that every frame holds one message: its number and its length,
//! two bytes each, and its body.
//!
//! The order of the frames, the prologue and what a device answers are those
//! of `aioesphomeapi` 44.24.1 (MIT, `_frame_helper/noise.py`).

use super::key::Key;
use super::trouble::Trouble;
use crate::error::EsphomeError;
use crate::frame::{ApiFrame, FrameDecode};
use snow::{Builder, HandshakeState, TransportState};
use std::time::Duration;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::time::timeout;

/// The longest message that is read. An encrypted one cannot be longer, and
/// no device has the memory for a longer one.
pub const LONGEST_MESSAGE: usize = 65_535;

/// How long a device may take to take in what it is told. The network keeps
/// some of it for the device, so this is only for one that reads nothing any
/// more.
const PATIENCE: Duration = Duration::from_secs(10);

/// How much is read at once.
const PIECE: usize = 4096;

const PATTERN: &str = "Noise_NNpsk0_25519_ChaChaPoly_SHA256";
const PROLOGUE: &[u8] = b"NoiseAPIInit\0\0";
/// The first byte of every encrypted frame.
const SEALED: u8 = 0x01;
/// The first frame of the client: an empty one.
const GREETING: [u8; 3] = [SEALED, 0, 0];
/// What the check of a message adds to it.
const TAG: usize = 16;
/// What a device says when the other side has another key.
const OTHER_KEY: &[u8] = b"Handshake MAC failure";

/// A connection on which messages are exchanged.
pub struct Channel<S> {
    stream: S,
    /// What has arrived. The part before `used` has been read.
    inbox: Vec<u8>,
    used: usize,
    /// `None` if the connection is plain.
    cipher: Option<Box<TransportState>>,
    /// Whether half of a message may be on its way.
    is_cut_off: bool,
}

/// What a device says about itself before it knows whether the other side has
/// its key: its name, and since 2025.4 its address.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Greeting {
    pub name: Option<String>,
    pub mac: Option<String>,
}

impl Greeting {
    /// Both end with a zero, behind the number of the handshake.
    fn read(frame: &[u8]) -> Result<Self, Trouble> {
        let Some((&SEALED, rest)) = frame.split_first() else {
            return Err(Trouble::Garbled);
        };
        // What is behind the last zero is no text.
        let end = rest.iter().rposition(|byte| *byte == 0).unwrap_or(0);
        let mut texts = rest[..end].split(|byte| *byte == 0);
        let mut next = || {
            let text = texts.next().filter(|text| !text.is_empty())?;
            Some(String::from_utf8_lossy(text).into_owned())
        };
        Ok(Self {
            name: next(),
            mac: next(),
        })
    }
}

impl<S: AsyncRead + AsyncWrite + Unpin> Channel<S> {
    /// Begin on `stream`, with `key` if the device has one. `check` looks at
    /// what the device says about itself before anything else is exchanged.
    pub async fn open(
        stream: S,
        key: Option<&Key>,
        check: impl FnOnce(&Greeting) -> Result<(), Trouble>,
    ) -> Result<Self, Trouble> {
        let mut channel = Self {
            stream,
            inbox: Vec::new(),
            used: 0,
            cipher: None,
            is_cut_off: false,
        };
        if let Some(key) = key {
            channel.make_keys(key, check).await?;
        }
        Ok(channel)
    }

    async fn make_keys(
        &mut self,
        key: &Key,
        check: impl FnOnce(&Greeting) -> Result<(), Trouble>,
    ) -> Result<(), Trouble> {
        // Neither of them fails: the pattern is one the library has.
        let mut handshake = begin(key).map_err(|_| Trouble::Garbled)?;
        let mut first = [0; 128];
        let length = handshake
            .write_message(&[], &mut first)
            .map_err(|_| Trouble::Garbled)?;

        let mut hello = GREETING.to_vec();
        push_sealed(&mut hello, &[&[0], &first[..length]]);
        self.write(&hello).await?;

        let greeting = Greeting::read(&self.sealed().await?)?;
        check(&greeting)?;
        let answer = self.sealed().await?;
        match answer.split_first() {
            Some((0, answer)) => {
                let mut nothing = vec![0; answer.len()];
                handshake
                    .read_message(answer, &mut nothing)
                    .map_err(|_| Trouble::WrongKey)?;
            }
            Some((_, OTHER_KEY)) => return Err(Trouble::WrongKey),
            _ => return Err(Trouble::Garbled),
        }
        let cipher = handshake
            .into_transport_mode()
            .map_err(|_| Trouble::Garbled)?;
        self.cipher = Some(Box::new(cipher));
        Ok(())
    }

    /// The next message: its number and its body. Nothing is lost when this is
    /// dropped before it is done.
    pub async fn next(&mut self) -> Result<ApiFrame, Trouble> {
        loop {
            let message = if self.cipher.is_some() {
                let frame = self.take_sealed()?;
                frame.map(|frame| self.unseal(&frame)).transpose()?
            } else {
                self.take_plain()?
            };
            if let Some(message) = message {
                return Ok(message);
            }
            self.fill().await?;
        }
    }

    /// Send messages, each a number and a body, in one go.
    ///
    /// When this fails or is dropped before it is done, half of a message may
    /// be on its way, and the connection is of no use any more.
    pub async fn send(&mut self, messages: Vec<(u32, Vec<u8>)>) -> Result<(), Trouble> {
        let mut bytes = Vec::new();
        for (number, body) in messages {
            match &mut self.cipher {
                Some(cipher) => seal(cipher, number, &body, &mut bytes)?,
                None => ApiFrame::new(number, body).encode_into(&mut bytes),
            }
        }
        self.write(&bytes).await
    }

    /// Whether a [`send`](Self::send) was dropped before it was done.
    pub const fn is_cut_off(&self) -> bool {
        self.is_cut_off
    }

    async fn write(&mut self, bytes: &[u8]) -> Result<(), Trouble> {
        self.is_cut_off = true;
        match timeout(PATIENCE, self.stream.write_all(bytes)).await {
            Ok(Ok(())) => {
                self.is_cut_off = false;
                Ok(())
            }
            Ok(Err(_)) => Err(Trouble::Closed),
            Err(_) => Err(Trouble::Silent),
        }
    }

    /// Wait for more bytes.
    async fn fill(&mut self) -> Result<(), Trouble> {
        self.inbox.drain(..self.used);
        self.used = 0;
        self.inbox.reserve(PIECE);
        match self.stream.read_buf(&mut self.inbox).await {
            Ok(0) | Err(_) => Err(Trouble::Closed),
            Ok(_) => Ok(()),
        }
    }

    fn take_plain(&mut self) -> Result<Option<ApiFrame>, Trouble> {
        let read = ApiFrame::decode_within(&self.inbox[self.used..], LONGEST_MESSAGE);
        match read {
            Ok(FrameDecode::Frame { frame, consumed }) => {
                self.used += consumed;
                Ok(Some(frame))
            }
            Ok(FrameDecode::Incomplete) => Ok(None),
            Err(EsphomeError::EncryptedFrame) => Err(Trouble::NeedsKey),
            Err(EsphomeError::BadPreamble(_)) => Err(Trouble::NoSuchDevice),
            Err(_) => Err(Trouble::TooLong),
        }
    }

    /// The next encrypted frame, as far as it has arrived.
    fn take_sealed(&mut self) -> Result<Option<Vec<u8>>, Trouble> {
        let arrived = &self.inbox[self.used..];
        match arrived.first() {
            None | Some(&SEALED) => {}
            Some(0) => return Err(Trouble::HasNoKey),
            Some(_) => return Err(Trouble::NoSuchDevice),
        }
        let Some((&[_, high, low], rest)) = arrived.split_first_chunk() else {
            return Ok(None);
        };
        let length = usize::from(u16::from_be_bytes([high, low]));
        let Some(frame) = rest.get(..length) else {
            return Ok(None);
        };
        let frame = frame.to_vec();
        self.used += 3 + length;
        Ok(Some(frame))
    }

    async fn sealed(&mut self) -> Result<Vec<u8>, Trouble> {
        loop {
            if let Some(frame) = self.take_sealed()? {
                return Ok(frame);
            }
            self.fill().await?;
        }
    }

    fn unseal(&mut self, frame: &[u8]) -> Result<ApiFrame, Trouble> {
        let cipher = self.cipher.as_mut().ok_or(Trouble::Garbled)?;
        let mut message = vec![0; frame.len()];
        let length = cipher
            .read_message(frame, &mut message)
            .map_err(|_| Trouble::Garbled)?;
        message.truncate(length);
        // The length in there is that of the body once more.
        let Some((&[high, low, _, _], body)) = message.split_first_chunk() else {
            return Err(Trouble::Garbled);
        };
        let number = u16::from_be_bytes([high, low]);
        Ok(ApiFrame::new(number.into(), body.to_vec()))
    }
}

fn begin(key: &Key) -> Result<HandshakeState, snow::Error> {
    Builder::new(PATTERN.parse()?)
        .prologue(PROLOGUE)?
        .psk(0, key.bytes())?
        .build_initiator()
}

/// Append an encrypted frame with `parts` in it. They are short.
fn push_sealed(bytes: &mut Vec<u8>, parts: &[&[u8]]) {
    let length: usize = parts.iter().map(|part| part.len()).sum();
    bytes.push(SEALED);
    bytes.extend(u16::try_from(length).unwrap_or(u16::MAX).to_be_bytes());
    for part in parts {
        bytes.extend_from_slice(part);
    }
}

fn seal(
    cipher: &mut TransportState,
    number: u32,
    body: &[u8],
    bytes: &mut Vec<u8>,
) -> Result<(), Trouble> {
    // What a home sends is far from this long.
    let number = u16::try_from(number).map_err(|_| Trouble::TooLong)?;
    let length = u16::try_from(body.len()).map_err(|_| Trouble::TooLong)?;
    let message = [&number.to_be_bytes(), &length.to_be_bytes(), body].concat();
    let mut frame = vec![0; message.len() + TAG];
    let written = cipher
        .write_message(&message, &mut frame)
        .map_err(|_| Trouble::TooLong)?;
    push_sealed(bytes, &[&frame[..written]]);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::{Channel, Greeting, LONGEST_MESSAGE, PATIENCE, PATTERN, PROLOGUE};
    use crate::adapter::key::Key;
    use crate::adapter::trouble::Trouble;
    use crate::frame::ApiFrame;
    use snow::{Builder, TransportState};
    use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream, duplex};
    use tokio::time::timeout;

    type TestError = Box<dyn std::error::Error + Send + Sync>;
    type TestResult = Result<(), TestError>;

    const KEY: [u8; 32] = [5; 32];

    fn sealed(content: &[u8]) -> Result<Vec<u8>, TestError> {
        let length = u16::try_from(content.len())?.to_be_bytes();
        Ok([&b"\x01"[..], &length, content].concat())
    }

    /// The device's side of the handshake, which sends `hello` first.
    async fn device(stream: &mut DuplexStream, hello: &[u8]) -> Result<TransportState, TestError> {
        let mut handshake = Builder::new(PATTERN.parse()?)
            .prologue(PROLOGUE)?
            .psk(0, &KEY)?
            .build_responder()?;
        // The greeting, and the first message with a zero before it.
        let mut first = [0; 3 + 3 + 1 + 48];
        stream.read_exact(&mut first).await?;
        let mut answer = [0; 64];
        handshake.read_message(&first[7..], &mut answer)?;
        stream.write_all(&sealed(hello)?).await?;
        let length = handshake.write_message(&[], &mut answer[1..])?;
        answer[0] = 0;
        stream.write_all(&sealed(&answer[..=length])?).await?;
        Ok(handshake.into_transport_mode()?)
    }

    type Opened = Result<Channel<DuplexStream>, Trouble>;

    /// Both sides of an encrypted connection.
    async fn encrypted() -> Result<(Opened, DuplexStream, TransportState), TestError> {
        let (ours, mut theirs) = duplex(LONGEST_MESSAGE);
        let key = Key::from(KEY);
        let check = |greeting: &Greeting| {
            assert_eq!(greeting.name.as_deref(), Some("plug"));
            assert_eq!(greeting.mac.as_deref(), Some("00005e005330"));
            Ok(())
        };
        let hello = b"\x01plug\x0000005e005330\0";
        let (channel, cipher) = tokio::join!(
            Channel::open(ours, Some(&key), check),
            device(&mut theirs, hello)
        );
        Ok((channel, theirs, cipher?))
    }

    fn unwrap<T>(result: Result<T, Trouble>) -> Result<T, TestError> {
        result.map_err(|trouble| format!("{trouble:?}").into())
    }

    /// The network cuts messages where it likes, and puts them together.
    #[tokio::test]
    async fn messages_arrive_in_pieces() -> TestResult {
        let messages = [(25, vec![7; 300]), (7, Vec::new()), (26, vec![1])];
        let (channel, mut theirs, mut cipher) = encrypted().await?;
        let mut bytes = Vec::new();
        for (number, body) in &messages {
            let head = [u16::try_from(*number)?, u16::try_from(body.len())?];
            let head: Vec<u8> = head.iter().flat_map(|part| part.to_be_bytes()).collect();
            let mut frame = vec![0; 400];
            let length = cipher.write_message(&[&head, &body[..]].concat(), &mut frame)?;
            bytes.extend(sealed(&frame[..length])?);
        }
        let plain: Vec<u8> = messages
            .iter()
            .flat_map(|(number, body)| ApiFrame::new(*number, body.clone()).encode())
            .collect();
        let (ours, mut other) = duplex(LONGEST_MESSAGE);
        let plain_channel = unwrap(Channel::open(ours, None, |_| Ok(())).await)?;

        let connections = [
            (unwrap(channel)?, &mut theirs, bytes),
            (plain_channel, &mut other, plain),
        ];
        for (mut channel, theirs, bytes) in connections {
            for at_once in [1, 2, 3, 7, bytes.len()] {
                // An encrypted message can be read once only.
                if at_once != 1 && channel.cipher.is_some() {
                    break;
                }
                let mut read = Vec::new();
                for piece in bytes.chunks(at_once) {
                    theirs.write_all(piece).await?;
                    // Whoever waits is interrupted, by an order say.
                    tokio::select! {
                        biased;
                        frame = channel.next() => {
                            let frame = unwrap(frame)?;
                            read.push((frame.message_type, frame.payload));
                        }
                        () = tokio::task::yield_now() => {}
                    }
                }
                while read.len() < messages.len() {
                    let frame = unwrap(channel.next().await)?;
                    read.push((frame.message_type, frame.payload));
                }
                assert_eq!(read, messages, "{at_once} at once");
            }
        }
        Ok(())
    }

    #[tokio::test]
    async fn a_message_that_was_changed_on_the_way_is_not_read() -> TestResult {
        for (content, change) in [(&b"\0\x07\0\0"[..], 1), (b"\0\x07\0", 0)] {
            let (channel, mut theirs, mut cipher) = encrypted().await?;
            let mut frame = [0; 64];
            let length = cipher.write_message(content, &mut frame)?;
            frame[2] ^= change;
            theirs.write_all(&sealed(&frame[..length])?).await?;
            // The second one is whole and too short to be a message.
            assert_eq!(unwrap(channel)?.next().await, Err(Trouble::Garbled));
        }
        Ok(())
    }

    /// Before 2022.2 a device said nothing about itself, and before 2025.4
    /// only its name.
    #[test]
    fn a_greeting_can_be_short() {
        let greeting = |name: Option<&str>, mac: Option<&str>| {
            Ok(Greeting {
                name: name.map(str::to_owned),
                mac: mac.map(str::to_owned),
            })
        };
        for (frame, expected) in [
            (&b"\x01"[..], greeting(None, None)),
            (b"\x01plug", greeting(None, None)),
            (b"\x01plug\0", greeting(Some("plug"), None)),
            (b"\x01plug\0rest", greeting(Some("plug"), None)),
            (b"\x01plug\0mac\0", greeting(Some("plug"), Some("mac"))),
            (b"\x01plug\0mac\0rest", greeting(Some("plug"), Some("mac"))),
            (b"", Err(Trouble::Garbled)),
            // Another way to make the keys.
            (b"\x02plug\0", Err(Trouble::Garbled)),
        ] {
            assert_eq!(Greeting::read(frame), expected, "{frame:?}");
        }
    }

    #[tokio::test]
    async fn a_device_that_refuses_says_why() -> TestResult {
        for (answer, expected) in [
            (&b"\x01Handshake MAC failure"[..], Trouble::WrongKey),
            (b"\x01Bad indicator byte", Trouble::Garbled),
            (b"", Trouble::Garbled),
            // It says yes, and does not have the key.
            (&[0; 49], Trouble::WrongKey),
        ] {
            let (ours, mut theirs) = duplex(1024);
            theirs.write_all(&sealed(b"\x01plug\0")?).await?;
            theirs.write_all(&sealed(answer)?).await?;
            let key = Key::from(KEY);
            let opened = Channel::open(ours, Some(&key), |_| Ok(())).await;
            assert_eq!(opened.err(), Some(expected), "{answer:?}");
        }
        Ok(())
    }

    /// It is not the one that belongs there, so it hears nothing more. Nobody
    /// waits for its answer either.
    #[tokio::test(start_paused = true)]
    async fn another_device_is_left_before_anything_is_said() -> TestResult {
        let (ours, mut theirs) = duplex(1024);
        theirs.write_all(&sealed(b"\x01other\0")?).await?;
        let key = Key::from(KEY);
        let check = |greeting: &Greeting| {
            assert_eq!(greeting.name.as_deref(), Some("other"));
            Err(Trouble::OtherName)
        };
        let opened = timeout(PATIENCE, Channel::open(ours, Some(&key), check)).await?;
        assert_eq!(opened.err(), Some(Trouble::OtherName));
        Ok(())
    }
}
