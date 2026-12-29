// SPDX-License-Identifier: Apache-2.0
//! A small access point for the tests: HTTPS on 127.0.0.1 with a certificate
//! of its own, the configuration, commands and the WebSocket.

use crate::house::{UUID, house};
use crate::support::TestError;
use base64::Engine as _;
use futures_util::{SinkExt as _, StreamExt as _};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::future::{Ready, ready};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::broadcast;
use tokio::task::{JoinHandle, JoinSet};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;
use tokio_rustls::server::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;
use tokio_tungstenite::tungstenite::protocol::frame::Frame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::{Data, OpCode};

pub const USER: &str = "example-user";
pub const PASSWORD: &str = "example-word";

/// How the access point behaves.
#[derive(Debug, Clone, Default)]
pub struct Manners {
    /// It does not take the name and the password.
    pub forgets_users: bool,
    /// It answers a request for the configuration with this status and text.
    pub configuration: Option<(u16, String)>,
    /// It takes so long for the configuration.
    pub slow: Duration,
    /// It takes so long for a command.
    pub slow_command: Duration,
    /// It opens the WebSocket with the wrong word.
    pub is_no_websocket: bool,
    /// It says long things in several frames.
    pub says_in_parts: bool,
    /// What it does with commands.
    pub obeys: Obeys,
    /// What it does with connections.
    pub line: Line,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Line {
    #[default]
    Usual,
    /// It says everything it knows when somebody opens the WebSocket.
    Repeats,
    /// It ends each connection after one answer without saying so.
    HangsUp,
    /// It reads nothing on the WebSocket any more, and says nothing.
    Deaf,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Obeys {
    /// It does what it is told and says so.
    #[default]
    Aloud,
    /// It takes the command, and nothing comes of it.
    Silently,
    /// It says that it has not done it.
    Not,
    /// It answers with an error.
    Error,
    /// It answers with something that nobody can read.
    Unreadably,
    /// It answers, and does not say whether it has done it.
    WithoutResult,
    /// It never answers.
    Never,
    /// It ends the connection instead of an answer, and behaves again.
    HangsUpOnce,
    /// The same, after it has done what it was told.
    HangsUpAfterwards,
}

/// A command that has reached the access point: the name of the channel, the
/// meaning of the datapoint, and the value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Written {
    pub name: String,
    pub pairing: u64,
    pub value: String,
}

struct Inner {
    manners: Mutex<Manners>,
    house: Mutex<Value>,
    written: Mutex<Vec<(Instant, Written)>>,
    /// How often somebody has asked for the configuration.
    looks: Mutex<usize>,
    /// The `Authorization` of every request, and the path.
    signed: Mutex<Vec<String>>,
    paths: Mutex<Vec<String>>,
    /// How many commands it is busy with, and the most there ever were.
    busy: Mutex<(usize, usize)>,
    says: broadcast::Sender<String>,
}

pub struct AccessPoint {
    inner: Arc<Inner>,
    pub address: SocketAddr,
    /// Bound without listening, so nobody else gets the port while it is away.
    #[expect(dead_code, reason = "it only has to be there")]
    held: TcpSocket,
    acceptor: TlsAcceptor,
    running: Option<JoinHandle<()>>,
}

impl AccessPoint {
    pub fn start() -> Ready<Result<Self, TestError>> {
        Self::with(house())
    }

    /// Start an access point that knows `house`. It is there at once.
    pub fn with(house: Value) -> Ready<Result<Self, TestError>> {
        ready(Self::knowing(house))
    }

    fn knowing(house: Value) -> Result<Self, TestError> {
        let inner = Arc::new(Inner {
            manners: Mutex::default(),
            house: Mutex::new(house),
            written: Mutex::default(),
            looks: Mutex::default(),
            signed: Mutex::default(),
            paths: Mutex::default(),
            busy: Mutex::default(),
            says: broadcast::channel(4096).0,
        });
        let (held, address) = hold_address()?;
        let listener = listener(address)?;
        let acceptor = new_certificate()?;
        let running = tokio::spawn(serve(listener, acceptor.clone(), inner.clone()));
        Ok(Self {
            inner,
            address,
            held,
            acceptor,
            running: Some(running),
        })
    }

    pub fn behave(&self, change: impl FnOnce(&mut Manners)) {
        change(&mut self.inner.manners.lock());
    }

    /// The commands so far.
    pub fn written(&self) -> Vec<Written> {
        let written = self.inner.written.lock();
        written.iter().map(|(_, written)| written.clone()).collect()
    }

    /// The meaning and the value of every command so far for `name`.
    pub fn commands(&self, name: &str) -> Vec<(u64, String)> {
        let mut written = self.written();
        written.retain(|written| written.name == name);
        written
            .into_iter()
            .map(|written| (written.pairing, written.value))
            .collect()
    }

    pub fn looks(&self) -> usize {
        *self.inner.looks.lock()
    }

    /// How many have the WebSocket open.
    pub fn listeners(&self) -> usize {
        self.inner.says.receiver_count()
    }

    pub fn signed(&self) -> Vec<String> {
        self.inner.signed.lock().clone()
    }

    pub fn paths(&self) -> Vec<String> {
        self.inner.paths.lock().clone()
    }

    /// The most commands it was ever busy with at once.
    pub fn most_at_once(&self) -> usize {
        self.inner.busy.lock().1
    }

    /// Something in the house says `value`, and everybody hears of it.
    pub fn says(&self, name: &str, pairing: u64, value: &str) -> Result<(), TestError> {
        self.inner.says(name, "outputs", pairing, value, true)
    }

    /// Something in the house changes while nobody hears of it.
    pub fn is_silently(&self, name: &str, pairing: u64, value: &str) -> Result<(), TestError> {
        self.inner.says(name, "outputs", pairing, value, false)
    }

    /// Change the house, and say what `change` returns: the body of a message.
    pub fn changes(&self, change: impl FnOnce(&mut Value) -> Value) {
        let body = change(&mut self.inner.house.lock()[UUID]);
        if !body.is_null() {
            self.send(&json!({ UUID: body }).to_string());
        }
    }

    /// Send `text` on the WebSocket as it is.
    pub fn send(&self, text: &str) {
        let _ = self.inner.says.send(text.to_owned());
    }

    /// Say once more how everything is, as an access point does for a while
    /// after its start.
    pub fn repeats(&self) {
        for message in self.inner.everything() {
            self.send(&message);
        }
    }

    /// Pull the plug: every connection ends, and there is no new one.
    pub async fn goes_away(&mut self) {
        if let Some(running) = self.running.take() {
            running.abort();
            let _ = running.await;
        }
    }

    /// Put the plug back in.
    pub async fn comes_back(&mut self) -> Result<(), TestError> {
        self.goes_away().await;
        let listener = listener(self.address)?;
        let served = serve(listener, self.acceptor.clone(), self.inner.clone());
        self.running = Some(tokio::spawn(served));
        Ok(())
    }

    /// Another device is at the address from now on.
    pub async fn is_replaced(&mut self) -> Result<(), TestError> {
        self.acceptor = new_certificate()?;
        self.comes_back().await
    }
}

impl Drop for AccessPoint {
    fn drop(&mut self) {
        if let Some(running) = self.running.take() {
            running.abort();
        }
    }
}

/// Bind a new port without listening. The socket keeps other users away.
fn hold_address() -> Result<(TcpSocket, SocketAddr), TestError> {
    let socket = TcpSocket::new_v4()?;
    socket.set_reuseport(true)?;
    socket.bind(SocketAddr::from(([127, 0, 0, 1], 0)))?;
    let address = socket.local_addr()?;
    Ok((socket, address))
}

/// Listen at an address that the access point is holding.
fn listener(address: SocketAddr) -> Result<TcpListener, TestError> {
    let socket = TcpSocket::new_v4()?;
    socket.set_reuseport(true)?;
    socket.bind(address)?;
    Ok(socket.listen(1024)?)
}

/// A certificate made for this access point, by itself.
fn new_certificate() -> Result<TlsAcceptor, TestError> {
    let key = rcgen::KeyPair::generate()?;
    let about = rcgen::CertificateParams::new(vec!["access-point.example.com".to_owned()])?;
    let certificate = about.self_signed(&key)?;
    let key = PrivateKeyDer::try_from(key.serialize_der())?;
    let config = ServerConfig::builder_with_provider(cave_home_freeathome::tls::provider())
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![certificate.der().clone()], key)?;
    Ok(TlsAcceptor::from(Arc::new(config)))
}

/// Take connections until the task is ended, and all of them with it.
async fn serve(listener: TcpListener, acceptor: TlsAcceptor, inner: Arc<Inner>) {
    let mut open = JoinSet::new();
    while let Ok((socket, _)) = listener.accept().await {
        let (acceptor, inner) = (acceptor.clone(), inner.clone());
        open.spawn(async move { inner.connection(socket, acceptor).await });
        while open.try_join_next().is_some() {}
    }
}

struct Request {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: String,
}

/// The next request on `socket`, with what has been read before in `read`.
async fn next_request(socket: &mut TlsStream<TcpStream>, read: &mut Vec<u8>) -> Option<Request> {
    let end = loop {
        if let Some(end) = read.windows(4).position(|end| end == b"\r\n\r\n") {
            break end;
        }
        if socket.read_buf(read).await.ok()? == 0 {
            return None;
        }
    };
    let head = String::from_utf8(read.drain(..end + 4).collect()).ok()?;
    let mut lines = head.lines();
    let mut first = lines.next()?.split(' ');
    let headers: BTreeMap<String, String> = lines
        .filter_map(|line| line.split_once(": "))
        .map(|(name, value)| (name.to_lowercase(), value.to_owned()))
        .collect();
    let length = headers.get("content-length");
    let length: usize = length.map_or(Some(0), |length| length.parse().ok())?;
    while read.len() < length {
        if socket.read_buf(read).await.ok()? == 0 {
            return None;
        }
    }
    Some(Request {
        method: first.next()?.to_owned(),
        path: first.next()?.to_owned(),
        headers,
        body: String::from_utf8(read.drain(..length).collect()).ok()?,
    })
}

impl Inner {
    async fn connection(&self, socket: TcpStream, acceptor: TlsAcceptor) -> Option<()> {
        socket.set_nodelay(true).ok()?;
        let mut socket = acceptor.accept(socket).await.ok()?;
        let mut read = Vec::new();
        loop {
            let request = next_request(&mut socket, &mut read).await?;
            let signed = request.headers.get("authorization").cloned();
            self.signed.lock().push(signed.clone().unwrap_or_default());
            self.paths.lock().push(request.path.clone());
            let encoded =
                base64::engine::general_purpose::STANDARD.encode(format!("{USER}:{PASSWORD}"));
            let is_known = signed == Some(format!("Basic {encoded}"));
            let (status, body) = if !is_known || self.manners.lock().forgets_users {
                (401, "Unauthorized".to_owned())
            } else if request.path == "/fhapi/v1/api/ws" {
                return self.listener(socket, &request).await;
            } else {
                self.answer(&request).await?
            };
            // Another place, if that is the answer.
            let (body, place) = if status == 302 {
                (String::new(), format!("Location: {body}\r\n"))
            } else {
                (body, String::new())
            };
            let head = format!(
                "HTTP/1.1 {status} Example\r\nContent-Type: application/json\r\n{place}\
                 Content-Length: {}\r\n\r\n",
                body.len()
            );
            socket.write_all(head.as_bytes()).await.ok()?;
            socket.write_all(body.as_bytes()).await.ok()?;
            socket.flush().await.ok()?;
            if self.line() == Line::HangsUp {
                return None;
            }
        }
    }

    /// Somebody who has opened the WebSocket.
    async fn listener(&self, mut socket: TlsStream<TcpStream>, request: &Request) -> Option<()> {
        let mut said = self.says.subscribe();
        let mut key = derive_accept_key(request.headers.get("sec-websocket-key")?.as_bytes());
        if self.manners.lock().is_no_websocket {
            key = key.to_lowercase();
        }
        let head = format!(
            "HTTP/1.1 101 Switching Protocols\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
             Sec-WebSocket-Accept: {key}\r\n\r\n"
        );
        socket.write_all(head.as_bytes()).await.ok()?;
        let mut socket = WebSocketStream::from_raw_socket(socket, Role::Server, None).await;
        if self.line() == Line::Repeats {
            for message in self.everything() {
                socket.send(Message::Text(message.into())).await.ok()?;
            }
        }
        loop {
            if self.line() == Line::Deaf {
                std::future::pending::<()>().await;
            }
            tokio::select! {
                text = said.recv() => {
                    let text = text.ok()?;
                    if self.manners.lock().says_in_parts {
                        for frame in in_parts(&text) {
                            socket.send(Message::Frame(frame)).await.ok()?;
                        }
                    } else {
                        socket.send(Message::Text(text.into())).await.ok()?;
                    }
                }
                frame = socket.next() => {
                    // Whoever listens may only listen, and ping.
                    match frame?.ok()? {
                        Message::Ping(_) | Message::Close(_) => {}
                        _ => return None,
                    }
                }
            }
        }
    }

    fn line(&self) -> Line {
        self.manners.lock().line
    }

    /// One message for each output there is, with the value it has.
    fn everything(&self) -> Vec<String> {
        let house = self.house.lock().clone();
        let mut messages = Vec::new();
        for (serial, device) in house[UUID]["devices"].as_object().into_iter().flatten() {
            for (id, channel) in device["channels"].as_object().into_iter().flatten() {
                for (point, fields) in channel["outputs"].as_object().into_iter().flatten() {
                    let address = format!("{serial}/{id}/{point}");
                    messages.push(message(&address, &fields["value"]));
                }
            }
        }
        messages
    }

    async fn answer(&self, request: &Request) -> Option<(u16, String)> {
        let manners = self.manners.lock().clone();
        let path = request.path.strip_prefix("/fhapi/v1/api/rest/");
        let answer = match (request.method.as_str(), path.unwrap_or_default()) {
            ("GET", "configuration") => {
                *self.looks.lock() += 1;
                // What is said while it is on its way is newer.
                let known = self.house.lock().to_string();
                tokio::time::sleep(manners.slow).await;
                manners.configuration.unwrap_or((200, known))
            }
            ("GET", "devicelist") => {
                let house = self.house.lock().clone();
                let devices = house[UUID]["devices"].as_object().into_iter().flatten();
                let serials: Vec<_> = devices.map(|(serial, _)| serial).collect();
                (200, json!({ UUID: serials }).to_string())
            }
            ("GET", path) if path.starts_with("datapoint/") => {
                let address = path.rsplit('/').next().unwrap_or_default();
                let house = self.house.lock().clone();
                let mut parts = address.split('.');
                let mut part = || parts.next().unwrap_or_default().to_owned();
                let channel = &house[UUID]["devices"][part()]["channels"][part()];
                let point = part();
                let value = channel["outputs"].get(&point);
                let value = value.or_else(|| channel["inputs"].get(&point));
                let values = [value.map(|point| &point["value"])];
                (200, json!({ UUID: { "values": values } }).to_string())
            }
            ("PUT", path) => {
                let address = path.strip_prefix(&format!("datapoint/{UUID}/"));
                let Some(address) = address.filter(|address| !address.contains('/')) else {
                    return Some((404, "Not Found".to_owned()));
                };
                self.command(address, &request.body, &manners).await?
            }
            _ => (404, "Not Found".to_owned()),
        };
        Some(answer)
    }

    async fn command(
        &self,
        address: &str,
        value: &str,
        manners: &Manners,
    ) -> Option<(u16, String)> {
        let found = {
            let house = self.house.lock().clone();
            let mut parts = address.split('.');
            let mut part = || parts.next().unwrap_or_default().to_owned();
            let channel = &house[UUID]["devices"][part()]["channels"][part()];
            let pairing = channel["inputs"][part()]["pairingID"].as_u64();
            pairing.map(|pairing| Written {
                name: channel["displayName"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned(),
                pairing,
                value: value.to_owned(),
            })
        };
        let Some(written) = found else {
            return Some((404, "Not Found".to_owned()));
        };
        self.written.lock().push((Instant::now(), written.clone()));
        {
            let mut busy = self.busy.lock();
            busy.0 += 1;
            busy.1 = busy.1.max(busy.0);
        }
        tokio::time::sleep(manners.slow_command).await;
        self.busy.lock().0 -= 1;
        match manners.obeys {
            Obeys::Never => std::future::pending().await,
            Obeys::Error => return Some((502, "Bad Gateway".to_owned())),
            Obeys::Not => {
                return Some((200, json!({ UUID: { "result": "error" } }).to_string()));
            }
            Obeys::Unreadably => return Some((200, "<html>".to_owned())),
            Obeys::WithoutResult => return Some((200, json!({ UUID: {} }).to_string())),
            Obeys::HangsUpOnce => {
                self.manners.lock().obeys = Obeys::Aloud;
                return None;
            }
            Obeys::HangsUpAfterwards => {
                self.manners.lock().obeys = Obeys::Aloud;
                self.obey(&written);
                return None;
            }
            Obeys::Silently => {}
            Obeys::Aloud => self.obey(&written),
        }
        Some((200, json!({ UUID: { "result": "OK" } }).to_string()))
    }

    /// Do what a command says, as a device does it: it says itself how it is
    /// afterwards. A blind only starts to move; when it is there says the test.
    fn obey(&self, written: &Written) {
        let Written {
            name,
            pairing,
            value,
        } = written;
        let part: f64 = value.parse().unwrap_or_default();
        let says: Vec<(u64, String)> = match pairing {
            // On: with the brightness of last time, or all of it.
            1 | 2 => vec![(256, value.clone())],
            17 => vec![
                (272, value.clone()),
                (256, if part > 0.0 { "1" } else { "0" }.to_owned()),
            ],
            32 => vec![(288, if value == "0" { "2" } else { "3" }.to_owned())],
            33 => vec![(288, "1".to_owned())],
            35 => {
                let now = self.value(name, 289).parse().unwrap_or(0.0);
                vec![(288, if part < now { "2" } else { "3" }.to_owned())]
            }
            22 => vec![(280, value.clone())],
            36 => vec![(290, value.clone())],
            320 => vec![(51, value.clone())],
            66 => vec![(56, value.clone())],
            58 => vec![(54, if value == "1" { "36" } else { "33" }.to_owned())],
            _ => Vec::new(),
        };
        for (pairing, value) in says {
            let _ = self.says(name, "outputs", pairing, &value, true);
        }
    }

    fn value(&self, name: &str, pairing: u64) -> String {
        let mut house = self.house.lock();
        find(&mut house, name, "outputs", pairing)
            .and_then(|(_, point)| point["value"].as_str().map(str::to_owned))
            .unwrap_or_default()
    }

    fn says(
        &self,
        name: &str,
        group: &str,
        pairing: u64,
        value: &str,
        aloud: bool,
    ) -> Result<(), TestError> {
        let mut house = self.house.lock();
        let (address, point) = find(&mut house, name, group, pairing)
            .ok_or_else(|| format!("`{name}` has no {pairing}"))?;
        point["value"] = json!(value);
        if aloud {
            let _ = self.says.send(message(&address, &json!(value)));
        }
        Ok(())
    }
}

/// The address and the fields of the datapoint of the channel `name`.
fn find<'a>(
    house: &'a mut Value,
    name: &str,
    group: &str,
    pairing: u64,
) -> Option<(String, &'a mut Value)> {
    for (serial, device) in house[UUID]["devices"].as_object_mut()? {
        for (id, channel) in device["channels"].as_object_mut().into_iter().flatten() {
            if channel["displayName"] != json!(name) {
                continue;
            }
            for (point, fields) in channel[group].as_object_mut().into_iter().flatten() {
                if fields["pairingID"] == json!(pairing) {
                    return Some((format!("{serial}/{id}/{point}"), fields));
                }
            }
        }
    }
    None
}

/// `text` as one message in frames of a megabyte.
fn in_parts(text: &str) -> Vec<Frame> {
    let parts: Vec<&[u8]> = text.as_bytes().chunks(1 << 20).collect();
    let last = parts.len().saturating_sub(1);
    let frame = |(place, part): (usize, &[u8])| {
        let kind = if place == 0 {
            Data::Text
        } else {
            Data::Continue
        };
        Frame::message(part.to_vec(), OpCode::Data(kind), place == last)
    };
    parts.into_iter().enumerate().map(frame).collect()
}

/// A message that says that a datapoint has a value.
fn message(address: &str, value: &Value) -> String {
    json!({ UUID: {
        "configDirty": "false", "datapoints": { address: value }, "scenesTriggered": {},
        "devices": {}, "devicesAdded": [], "devicesRemoved": [],
        "timestamp": "2026-01-15T12:00:00.000Z",
    } })
    .to_string()
}
