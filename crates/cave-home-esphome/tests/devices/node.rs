// SPDX-License-Identifier: Apache-2.0
//! A small `ESPHome` device for the tests: it listens on 127.0.0.1, plain or
//! encrypted, lists what it can do, tells its states to everybody who is
//! connected and notes what it is told.

use crate::support::{TestError, TestResult, a_moment, within};
use cave_home_esphome::frame::{ApiFrame, FrameDecode};
use cave_home_esphome::messages::*;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, broadcast, mpsc};
use tokio::task::JoinSet;

pub type Body = (u32, Vec<u8>);

/// What the device is, as whoever built it has set it up.
#[derive(Clone)]
pub struct Setup {
    pub version: (u32, u32),
    pub info: DeviceInfoResponse,
    pub key: Option<[u8; 32]>,
    pub password: Option<String>,
    /// What it lists, and the states it knows.
    pub things: Vec<Body>,
    pub states: Vec<Body>,
}

impl Setup {
    pub fn new(name: &str, friendly_name: &str, mac: &str) -> Self {
        Self {
            version: (1, 21),
            info: DeviceInfoResponse {
                name: name.into(),
                friendly_name: friendly_name.into(),
                mac_address: mac.into(),
                esphome_version: "2026.12.2".into(),
                model: "example board".into(),
                ..DeviceInfoResponse::default()
            },
            key: None,
            password: None,
            things: Vec::new(),
            states: Vec::new(),
        }
    }

    pub fn with(mut self, thing: &impl Numbered) -> Self {
        self.things.push(thing.body());
        self
    }

    pub fn being(mut self, state: &impl Numbered) -> Self {
        self.states.push(state.body());
        self
    }

    pub const fn with_key(mut self, key: [u8; 32]) -> Self {
        self.key = Some(key);
        self
    }

    /// Switch it on, at an address that nobody has used yet.
    pub async fn plug_in(self) -> Result<Node, TestError> {
        self.plug_in_at("127.0.0.1:0".parse()?).await
    }

    pub async fn plug_in_at(self, address: SocketAddr) -> Result<Node, TestError> {
        let listener = within("the address of a device", bind(address)).await??;
        let address = listener.local_addr()?;
        let (told, commands) = mpsc::unbounded_channel();
        let inside = Arc::new(Inside {
            states: Mutex::new(
                self.states
                    .iter()
                    .cloned()
                    .map(|is| (about(&is), is))
                    .collect(),
            ),
            setup: self,
            news: broadcast::channel(256).0,
            told,
            asked: Notify::new(),
        });
        let mut tasks = JoinSet::new();
        tasks.spawn(accept(listener, inside.clone()));
        Ok(Node {
            address,
            inside,
            commands,
            tasks,
        })
    }
}

/// An address is free a moment after the one who had it has gone.
async fn bind(address: SocketAddr) -> std::io::Result<TcpListener> {
    loop {
        match TcpListener::bind(address).await {
            Err(error) if error.kind() == std::io::ErrorKind::AddrInUse => {
                a_moment().await;
            }
            bound => return bound,
        }
    }
}

/// What a state is about: its kind and its key, which come first in it.
fn about(state: &Body) -> (u32, Vec<u8>) {
    (state.0, state.1.iter().take(5).copied().collect())
}

/// What the device tells its connections.
#[derive(Clone)]
enum News {
    State(Body),
    /// It says that it goes, and goes when the others know.
    Goodbye,
}

struct Inside {
    setup: Setup,
    states: Mutex<BTreeMap<(u32, Vec<u8>), Body>>,
    news: broadcast::Sender<News>,
    told: mpsc::UnboundedSender<Body>,
    /// Somebody has asked for the states.
    asked: Notify,
}

impl Inside {
    fn states(&self) -> MutexGuard<'_, BTreeMap<(u32, Vec<u8>), Body>> {
        self.states.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn says(&self, state: Body) {
        let mut states = self.states();
        states.insert(about(&state), state.clone());
        // Nobody may be connected.
        let _ = self.news.send(News::State(state));
        // Who subscribes gets this one either with the states or as news.
        drop(states);
    }
}

/// A device that has power.
pub struct Node {
    pub address: SocketAddr,
    inside: Arc<Inside>,
    commands: mpsc::UnboundedReceiver<Body>,
    /// They end when this is dropped.
    tasks: JoinSet<()>,
}

impl Node {
    /// Something about it changes, by itself or because somebody presses it.
    pub fn says(&self, state: &impl Numbered) {
        self.inside.says(state.body());
    }

    /// The next thing it is told, which is to be an `M`.
    pub async fn is_told<M: Numbered>(&mut self) -> Result<M, TestError> {
        let (number, body) = within("a command", self.commands.recv())
            .await?
            .ok_or("the device has no power")?;
        assert_eq!(number, M::NUMBER, "{body:?}");
        Ok(M::decode(&*body)?)
    }

    pub fn has_key(&self) -> bool {
        self.inside.setup.key.is_some()
    }

    /// How many commands have arrived that nobody has looked at.
    pub fn commands_left(&self) -> usize {
        self.commands.len()
    }

    /// How many are connected and have asked for the states.
    pub fn listeners(&self) -> usize {
        self.inside.news.receiver_count()
    }

    /// Wait until somebody is.
    pub async fn is_heard(&self) -> TestResult {
        within("a listener", async {
            while self.listeners() == 0 {
                self.inside.asked.notified().await;
            }
        })
        .await
    }

    /// It says goodbye to everybody, and is off then.
    pub async fn goes(self) -> Result<(Setup, SocketAddr), TestError> {
        let _ = self.inside.news.send(News::Goodbye);
        within("the goodbye", async {
            while self.inside.news.receiver_count() > 0 {
                a_moment().await;
            }
        })
        .await?;
        self.unplug().await
    }

    /// Take its power away: nobody hears a word. What it said last is what it
    /// says first when it is back.
    pub async fn unplug(mut self) -> Result<(Setup, SocketAddr), TestError> {
        self.tasks.shutdown().await;
        let mut setup = self.inside.setup.clone();
        setup.states = self.inside.states().values().cloned().collect();
        Ok((setup, self.address))
    }
}

async fn accept(listener: TcpListener, inside: Arc<Inside>) {
    let mut connections = JoinSet::new();
    while let Ok((stream, _)) = listener.accept().await {
        let inside = inside.clone();
        connections.spawn(async move {
            // The other side may go at any time.
            let _ = serve(stream, &inside).await;
        });
    }
}

async fn serve(stream: TcpStream, inside: &Inside) -> TestResult {
    let setup = &inside.setup;
    let mut wire = Wire::accept(stream, setup).await?;
    let mut news = None;
    loop {
        let (number, body) = tokio::select! {
            message = wire.next() => message?,
            Ok(event) = next_of(&mut news) => {
                match event {
                    News::State(state) => wire.send(&[state]).await?,
                    News::Goodbye => wire.send(&[DisconnectRequest::default().body()]).await?,
                }
                continue;
            }
        };
        match number {
            HelloRequest::NUMBER => {
                let hello = HelloResponse {
                    api_version_major: setup.version.0,
                    api_version_minor: setup.version.1,
                    server_info: "example".into(),
                    name: setup.info.name.clone(),
                    ..Default::default()
                };
                wire.send(&[hello.body()]).await?;
            }
            AuthenticationRequest::NUMBER => {
                let given = AuthenticationRequest::decode(&*body)?.password;
                if setup
                    .password
                    .as_ref()
                    .is_some_and(|password| *password != given)
                {
                    let wrong = AuthenticationResponse {
                        invalid_password: true,
                    };
                    wire.send(&[wrong.body()]).await?;
                    return Ok(());
                }
            }
            DeviceInfoRequest::NUMBER => wire.send(&[setup.info.body()]).await?,
            ListEntitiesRequest::NUMBER => {
                wire.send(&setup.things).await?;
                wire.send(&[ListEntitiesDoneResponse {}.body()]).await?;
            }
            SubscribeStatesRequest::NUMBER => {
                // Whatever changes from now on comes behind these.
                let states: Vec<Body> = {
                    let states = inside.states();
                    news = Some(inside.news.subscribe());
                    inside.asked.notify_one();
                    states.values().cloned().collect()
                };
                wire.send(&states).await?;
            }
            PingRequest::NUMBER => wire.send(&[PingResponse {}.body()]).await?,
            DisconnectRequest::NUMBER => {
                wire.send(&[DisconnectResponse {}.body()]).await?;
                return Ok(());
            }
            DisconnectResponse::NUMBER => return Ok(()),
            number => {
                let state = done(number, &body)?;
                inside.told.send((number, body))?;
                if let Some(state) = state {
                    inside.says(state);
                }
            }
        }
    }
}

async fn next_of(
    news: &mut Option<broadcast::Receiver<News>>,
) -> Result<News, broadcast::error::RecvError> {
    match news {
        Some(news) => news.recv().await,
        None => std::future::pending().await,
    }
}

/// What the device says when it has done what it was told, for the kinds that
/// do it at once.
fn done(number: u32, body: &[u8]) -> Result<Option<Body>, TestError> {
    Ok(match number {
        SwitchCommandRequest::NUMBER => {
            let command = SwitchCommandRequest::decode(body)?;
            let state = SwitchStateResponse {
                key: command.key,
                state: command.state,
                device_id: command.device_id,
                missing_state: false,
            };
            Some(state.body())
        }
        CoverCommandRequest::NUMBER => {
            let command = CoverCommandRequest::decode(body)?;
            let state = CoverStateResponse {
                key: command.key,
                position: command.position,
                tilt: command.tilt,
                device_id: command.device_id,
                ..CoverStateResponse::default()
            };
            Some(state.body())
        }
        LightCommandRequest::NUMBER => {
            let command = LightCommandRequest::decode(body)?;
            let state = LightStateResponse {
                key: command.key,
                state: command.state,
                brightness: if command.has_brightness {
                    command.brightness
                } else {
                    1.0
                },
                color_mode: command.color_mode,
                device_id: command.device_id,
                ..LightStateResponse::default()
            };
            Some(state.body())
        }
        _ => None,
    })
}

/// The device's side of a connection.
pub struct Wire {
    stream: TcpStream,
    inbox: Vec<u8>,
    cipher: Option<snow::TransportState>,
}

impl Wire {
    pub async fn accept(stream: TcpStream, setup: &Setup) -> Result<Self, TestError> {
        let mut wire = Self {
            stream,
            inbox: Vec::new(),
            cipher: None,
        };
        if let Some(key) = &setup.key {
            let mut handshake = snow::Builder::new("Noise_NNpsk0_25519_ChaChaPoly_SHA256".parse()?)
                .prologue(b"NoiseAPIInit\0\0")?
                .psk(0, key)?
                .build_responder()?;
            assert_eq!(wire.sealed().await?, b"", "the greeting is empty");
            let mac = setup.info.mac_address.replace(':', "").to_lowercase();
            let hello = [
                b"\x01",
                setup.info.name.as_bytes(),
                b"\0",
                mac.as_bytes(),
                b"\0",
            ];
            wire.push(&hello.concat()).await?;
            let first = wire.sealed().await?;
            let mut rest = [0; 256];
            if handshake.read_message(&first[1..], &mut rest).is_err() {
                wire.push(b"\x01Handshake MAC failure").await?;
                return Err("another key".into());
            }
            let length = handshake.write_message(&[], &mut rest)?;
            wire.push(&[&[0], &rest[..length]].concat()).await?;
            wire.cipher = Some(handshake.into_transport_mode()?);
        }
        Ok(wire)
    }

    pub async fn next(&mut self) -> Result<Body, TestError> {
        if self.cipher.is_some() {
            let frame = self.sealed().await?;
            let cipher = self.cipher.as_mut().ok_or("no cipher")?;
            let mut message = vec![0; frame.len()];
            let length = cipher.read_message(&frame, &mut message)?;
            let number = u16::from_be_bytes([message[0], message[1]]);
            let said = usize::from(u16::from_be_bytes([message[2], message[3]]));
            assert_eq!(said, length - 4, "the length in a message");
            return Ok((number.into(), message[4..length].to_vec()));
        }
        loop {
            if let FrameDecode::Frame { frame, consumed } = ApiFrame::decode(&self.inbox)? {
                self.inbox.drain(..consumed);
                return Ok((frame.message_type, frame.payload));
            }
            self.fill().await?;
        }
    }

    pub async fn send(&mut self, messages: &[Body]) -> TestResult {
        for (number, body) in messages {
            let Some(cipher) = &mut self.cipher else {
                let frame = ApiFrame::new(*number, body.clone()).encode();
                self.stream.write_all(&frame).await?;
                continue;
            };
            let number = u16::try_from(*number)?.to_be_bytes();
            let length = u16::try_from(body.len())?.to_be_bytes();
            let message = [&number, &length, &**body].concat();
            let mut frame = vec![0; message.len() + 16];
            cipher.write_message(&message, &mut frame)?;
            self.push(&frame).await?;
        }
        Ok(())
    }

    /// Wait for the first bytes, whatever they are.
    pub async fn first(&mut self) -> TestResult {
        self.fill().await
    }

    /// Send these bytes as they are.
    pub async fn raw(&mut self, bytes: &[u8]) -> TestResult {
        Ok(self.stream.write_all(bytes).await?)
    }

    async fn push(&mut self, frame: &[u8]) -> TestResult {
        let length = u16::try_from(frame.len())?.to_be_bytes();
        self.raw(&[&b"\x01"[..], &length, frame].concat()).await
    }

    async fn sealed(&mut self) -> Result<Vec<u8>, TestError> {
        loop {
            if let [1, high, low, rest @ ..] = &*self.inbox {
                let length = usize::from(u16::from_be_bytes([*high, *low]));
                if rest.len() >= length {
                    let frame = rest[..length].to_vec();
                    self.inbox.drain(..3 + length);
                    return Ok(frame);
                }
            } else if !self.inbox.is_empty() && self.inbox[0] != 1 {
                return Err("this device only speaks to those who have its key".into());
            }
            self.fill().await?;
        }
    }

    async fn fill(&mut self) -> TestResult {
        if self.stream.read_buf(&mut self.inbox).await? == 0 {
            return Err("the other side has gone".into());
        }
        Ok(())
    }
}
