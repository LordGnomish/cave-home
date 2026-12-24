// SPDX-License-Identifier: Apache-2.0
//! A console for the tests: HTTPS and WebSocket on an address of this computer.
//!
//! Its certificate is made for the run. It checks who asks, as a console does,
//! knows the things of the house, does what it is told and says what changes.

use super::{TestError, within};
use futures_util::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};
use std::io::ErrorKind;
use std::net::{Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::time::Duration;
use time::OffsetDateTime;
use time::macros::format_description;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};
use tokio::sync::{Notify, watch};
use tokio::task::JoinSet;
use tokio::time::sleep;
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::PrivatePkcs8KeyDer;
use tokio_rustls::server::TlsStream;
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

pub const NAME: &str = "hub";
pub const PASSWORD: &str = "a-password-for-the-tests";
pub const KEY: &str = "a-key-for-the-tests";
pub const TOKEN: &str = "a-token-for-the-tests";

/// The streams of messages, by path.
pub const NETWORK: &str = "/proxy/network/wss/s/default/events";
pub const PROTECT: &str = "/proxy/protect/ws/updates";
pub const EVENTS: &str = "/proxy/protect/integration/v1/subscribe/events";
pub const DEVICES: &str = "/proxy/protect/integration/v1/subscribe/devices";
pub const ACCESS: &str = "/api/v1/developer/devices/notifications";

/// A certificate and its key.
#[derive(Clone)]
pub struct Identity {
    pub certificate: Vec<u8>,
    key: Vec<u8>,
}

impl Identity {
    pub fn new() -> Result<Self, TestError> {
        let made = rcgen::generate_simple_self_signed(vec!["console.example.net".to_owned()])?;
        Ok(Self {
            certificate: made.cert.der().to_vec(),
            key: made.signing_key.serialize_der(),
        })
    }

    fn acceptor(&self) -> Result<TlsAcceptor, TestError> {
        let config = ServerConfig::builder_with_provider(crate::tls::provider())
            .with_safe_default_protocol_versions()?
            .with_no_client_auth()
            .with_single_cert(
                vec![self.certificate.clone().into()],
                PrivatePkcs8KeyDer::from(self.key.clone()).into(),
            )?;
        Ok(TlsAcceptor::from(Arc::new(config)))
    }
}

/// Something is wrong with the answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fault {
    /// This status, and nothing in it.
    Status(u16),
    /// No JSON.
    Garbage,
    /// What it has to say, in a form that nobody expects.
    OtherForm,
    /// An answer without a mistake, and more than anybody wants to read.
    TooLong,
    /// It is somewhere else.
    Moved,
    /// It comes when nothing goes wrong any more, and says what was so before.
    Late,
    /// It never comes.
    Silence,
}

/// What somebody has asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Asked {
    pub method: String,
    pub path: String,
    pub body: Value,
}

/// The things of the house, as the console knows them.
#[derive(Debug, Default)]
pub struct Things {
    pub active: Vec<Value>,
    pub known: Vec<Value>,
    pub wifi: Vec<Value>,
    pub nvr: Value,
    pub cameras: Vec<Value>,
    pub doors: Vec<Value>,
    pub readers: Vec<Value>,
    pub picture: Vec<u8>,
}

/// What the console knows, whether it runs or not.
pub struct Mind {
    pub things: Mutex<Things>,
    asked: Mutex<Vec<Asked>>,
    news: Notify,
    /// The cookies that are signed in.
    sessions: Mutex<BTreeSet<String>>,
    number: AtomicU64,
    pub password: Mutex<String>,
    /// By the beginning of the path.
    faults: Mutex<BTreeMap<String, Fault>>,
    /// Who listens, by path.
    ears: Mutex<Vec<(String, UnboundedSender<Message>)>>,
    /// Whether it does what it is told and says so.
    pub obeys: Mutex<bool>,
    /// How many seconds its clock is ahead of the right time.
    pub ahead: Mutex<i64>,
}

/// An address of this computer for one console.
///
/// All of 127.0.0.0/8 is this computer, and nearly everybody uses 127.0.0.1. There
/// any connection can take the port that a console has let go, and the console
/// could not start again at its place.
fn own_address() -> Ipv4Addr {
    /// Tells the addresses of one test process apart.
    static NUMBER: AtomicU8 = AtomicU8::new(1);
    let [.., high, low] = std::process::id().to_be_bytes();
    let number = NUMBER.fetch_add(1, Ordering::Relaxed);
    Ipv4Addr::new(127, high & 0x3f | 0x40, low, number)
}

/// Listen at `address`.
///
/// A console that starts again may have to wait for its port: a process that another
/// test has just begun has everything open that this one had, until it runs its own
/// program.
async fn listen(address: SocketAddr) -> Result<TcpListener, TestError> {
    let listening = async {
        loop {
            match TcpListener::bind(address).await {
                Err(error) if error.kind() == ErrorKind::AddrInUse => {
                    sleep(Duration::from_millis(5)).await;
                }
                listener => return listener,
            }
        }
    };
    Ok(within("the port of the console", listening).await??)
}

/// A running console.
pub struct Console {
    pub mind: Arc<Mind>,
    pub identity: Identity,
    pub address: SocketAddr,
    /// `true` when it stops.
    stop: watch::Sender<bool>,
    serving: tokio::task::JoinHandle<()>,
}

impl Console {
    pub async fn start(things: Things) -> Result<Self, TestError> {
        let mind = Arc::new(Mind {
            things: Mutex::new(things),
            asked: Mutex::default(),
            news: Notify::new(),
            sessions: Mutex::default(),
            number: AtomicU64::new(1),
            password: Mutex::new(PASSWORD.to_owned()),
            faults: Mutex::default(),
            ears: Mutex::default(),
            obeys: Mutex::new(true),
            ahead: Mutex::default(),
        });
        Self::run(mind, Identity::new()?, (own_address(), 0).into()).await
    }

    /// Start a console again at the same place, with this certificate.
    pub async fn again(
        mind: Arc<Mind>,
        identity: Identity,
        address: SocketAddr,
    ) -> Result<Self, TestError> {
        Self::run(mind, identity, address).await
    }

    async fn run(
        mind: Arc<Mind>,
        identity: Identity,
        address: SocketAddr,
    ) -> Result<Self, TestError> {
        let listener = listen(address).await?;
        let address = listener.local_addr()?;
        let acceptor = identity.acceptor()?;
        let (stop, mut stopped) = watch::channel(false);
        let known = mind.clone();
        let serving = tokio::spawn(async move {
            let mut guests = JoinSet::new();
            loop {
                tokio::select! {
                    _ = stopped.wait_for(|stop| *stop) => break,
                    guest = listener.accept() => {
                        let Ok((guest, _)) = guest else { continue };
                        let (acceptor, mind) = (acceptor.clone(), known.clone());
                        guests.spawn(async move {
                            // The other end may go away at any time.
                            let _ = serve(&mind, acceptor, guest).await;
                        });
                    }
                }
            }
            guests.shutdown().await;
        });
        Ok(Self {
            mind,
            identity,
            address,
            stop,
            serving,
        })
    }

    /// Stop without a word. Every connection is over.
    pub async fn stop(self) -> Result<(Arc<Mind>, Identity, SocketAddr), TestError> {
        self.stop.send_replace(true);
        within("the stop of the console", self.serving).await??;
        self.mind.ears.lock().clear();
        Ok((self.mind, self.identity, self.address))
    }
}

impl Mind {
    /// Say something to everybody who listens at `path`.
    pub fn says(&self, path: &str, message: &Message) {
        let mut ears = self.ears.lock();
        ears.retain(|(at, ear)| at != path || ear.send(message.clone()).is_ok());
    }

    /// Network says that something has changed.
    pub fn network(&self, about: &str, data: &Value) {
        let message = json!({"meta": {"rc": "ok", "message": about}, "data": [data]});
        self.says(NETWORK, &Message::text(message.to_string()));
    }

    /// Protect says that something has changed, on the stream of the pages.
    pub fn protect(&self, action: &str, model: &str, id: &str, data: &Value) {
        self.says(PROTECT, &Message::binary(update(action, model, id, data)));
    }

    /// Access says that something has happened.
    pub fn access(&self, event: &str, data: &Value) {
        self.access_of("", event, data);
    }

    /// The same about something at the hub with this address.
    pub fn access_of(&self, hub: &str, event: &str, data: &Value) {
        let message = json!({"event": event, "event_object_id": hub, "data": data});
        self.says(ACCESS, &Message::text(message.to_string()));
    }

    /// End every stream at `path` without stopping.
    pub fn hang_up(&self, path: &str) {
        self.ears.lock().retain(|(at, _)| at != path);
    }

    /// Have answers go wrong whose path begins with this, or go right again.
    pub fn fails(&self, path: &str, fault: Option<Fault>) {
        let mut faults = self.faults.lock();
        match fault {
            Some(fault) => faults.insert(path.to_owned(), fault),
            None => faults.remove(path),
        };
    }

    /// Every session is over.
    pub fn sign_out(&self) {
        self.sessions.lock().clear();
    }

    /// Everything that was asked for whose path begins with `path`.
    pub fn asked(&self, path: &str) -> Vec<Asked> {
        let mut asked = self.asked.lock().clone();
        asked.retain(|asked| asked.path.starts_with(path));
        asked
    }

    /// Wait until `path` was asked for `times` times.
    pub async fn is_asked(&self, path: &str, times: usize) -> Result<Asked, TestError> {
        let waiting = async {
            loop {
                let news = self.news.notified();
                let mut asked = self.asked(path);
                if asked.len() >= times {
                    return asked.pop();
                }
                news.await;
            }
        };
        let asked = within(path, waiting).await?;
        asked.ok_or_else(|| "nothing was asked".into())
    }

    /// Wait until somebody listens at `path`.
    pub async fn is_heard(&self, path: &str) -> Result<(), TestError> {
        within(path, async {
            loop {
                let news = self.news.notified();
                if self.ears.lock().iter().any(|(at, _)| at == path) {
                    return;
                }
                news.await;
            }
        })
        .await
    }
}

/// A message of Protect as it goes over the wire: two parts, each with eight
/// bytes in front, the second one compressed.
pub fn update(action: &str, model: &str, id: &str, data: &Value) -> Vec<u8> {
    use std::io::Write;
    let head = json!({"action": action, "newUpdateId": "u-9", "modelKey": model, "id": id});
    let mut packed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
    // Into memory: that does not fail.
    let _ = packed.write_all(data.to_string().as_bytes());
    let data = packed.finish().unwrap_or_default();
    let mut message = Vec::new();
    for (kind, is_packed, part) in [(1, 0, head.to_string().into_bytes()), (2, 1, data)] {
        message.extend([kind, 1, is_packed, 0]);
        message.extend(u32::try_from(part.len()).unwrap_or(0).to_be_bytes());
        message.extend(part);
    }
    message
}

struct Request {
    method: String,
    path: String,
    headers: BTreeMap<String, String>,
    body: Vec<u8>,
}

/// One connection: requests until it ends, or a stream of messages.
async fn serve(mind: &Mind, acceptor: TlsAcceptor, guest: TcpStream) -> Result<(), TestError> {
    guest.set_nodelay(true)?;
    let mut stream = acceptor.accept(guest).await?;
    while let Some(request) = read(&mut stream).await? {
        if request.headers.contains_key("sec-websocket-key") {
            return talk(mind, stream, &request).await;
        }
        let body = serde_json::from_slice(&request.body).unwrap_or(Value::Null);
        let path = request.path.clone();
        mind.asked.lock().push(Asked {
            method: request.method.clone(),
            path: path.clone(),
            body: body.clone(),
        });
        let faults = mind.faults.lock().clone();
        let mut faults = faults.into_iter();
        let fault = faults.find(|(at, _)| path.starts_with(at));
        let fault = fault.map(|(_, fault)| fault);
        let (status, headers, answer) = match fault {
            Some(Fault::Status(status)) => (status, String::new(), Vec::new()),
            Some(Fault::Moved) => (302, "location: /moved\r\n".to_owned(), Vec::new()),
            Some(Fault::Garbage) => (200, String::new(), b"<html>".to_vec()),
            Some(Fault::OtherForm) => {
                let (status, headers, answer) = mind.answer(&request, &body);
                let answer = String::from_utf8(answer)?.replace(['[', ']'], "");
                (status, headers, answer.into_bytes())
            }
            Some(Fault::TooLong) => {
                let mut answer = vec![b' '; 17 * 1024 * 1024];
                answer.extend(br#"{"meta":{"rc":"ok"},"data":[]}"#);
                (200, String::new(), answer)
            }
            Some(Fault::Late) => {
                let answer = mind.answer(&request, &body);
                mind.news.notify_waiters();
                while mind.faults.lock().keys().any(|at| path.starts_with(at)) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                answer
            }
            Some(Fault::Silence) => {
                mind.news.notify_waiters();
                std::future::pending::<()>().await;
                return Ok(());
            }
            None => mind.answer(&request, &body),
        };
        let head = format!(
            "HTTP/1.1 {status} X\r\ndate: {}\r\ncontent-length: {}\r\n{headers}\r\n",
            date(*mind.ahead.lock())?,
            answer.len()
        );
        stream.write_all(head.as_bytes()).await?;
        stream.write_all(&answer).await?;
        stream.flush().await?;
        mind.news.notify_waiters();
    }
    Ok(())
}

/// The next request, `None` if there is none any more.
async fn read(stream: &mut TlsStream<TcpStream>) -> Result<Option<Request>, TestError> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read_u8().await {
            Ok(byte) => head.push(byte),
            Err(_) if head.is_empty() => return Ok(None),
            Err(error) => return Err(error.into()),
        }
    }
    let head = String::from_utf8(head)?;
    let mut lines = head.lines();
    let mut first = lines.next().unwrap_or_default().split(' ');
    let (method, path) = (first.next(), first.next());
    let headers: BTreeMap<String, String> = lines
        .filter_map(|line| line.split_once(':'))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.trim().to_owned()))
        .collect();
    let length = headers.get("content-length");
    let length = length.map_or(Ok(0), |length| length.parse::<usize>())?;
    let mut body = vec![0; length];
    stream.read_exact(&mut body).await?;
    Ok(Some(Request {
        method: method.unwrap_or_default().to_owned(),
        path: path.unwrap_or_default().to_owned(),
        headers,
        body,
    }))
}

/// A stream of messages, until one of the two ends goes away.
async fn talk(
    mind: &Mind,
    mut stream: TlsStream<TcpStream>,
    request: &Request,
) -> Result<(), TestError> {
    let path = request.path.split('?').next().unwrap_or_default();
    if !mind.is_known(request) || is_elsewhere(path) {
        let refusal = "HTTP/1.1 401 X\r\ncontent-length: 0\r\n\r\n";
        stream.write_all(refusal.as_bytes()).await?;
        return Ok(());
    }
    let key = request.headers.get("sec-websocket-key");
    let accept = derive_accept_key(key.map(String::as_bytes).unwrap_or_default());
    let head = format!(
        "HTTP/1.1 101 X\r\nupgrade: websocket\r\nconnection: Upgrade\r\n\
         sec-websocket-accept: {accept}\r\n\r\n"
    );
    stream.write_all(head.as_bytes()).await?;
    let mut talk = WebSocketStream::from_raw_socket(stream, Role::Server, None).await;
    let (ear, mut words) = unbounded_channel();
    mind.ears.lock().push((path.to_owned(), ear));
    mind.asked.lock().push(Asked {
        method: "STREAM".to_owned(),
        path: request.path.clone(),
        body: Value::Null,
    });
    mind.news.notify_waiters();
    loop {
        tokio::select! {
            word = words.recv() => match word {
                Some(word) => talk.send(word).await?,
                None => return Ok(()),
            },
            // It answers questions by itself while somebody reads.
            question = talk.next() => if !matches!(question, Some(Ok(_))) {
                return Ok(());
            },
        }
    }
}

/// Whether `path` is about a site that this console does not have. It answers
/// as if nobody were signed in.
fn is_elsewhere(path: &str) -> bool {
    let mut parts = path.split('/').skip_while(|part| *part != "s").skip(1);
    path.starts_with("/proxy/network/") && parts.next().is_some_and(|site| site != "default")
}

type Answer = (u16, String, Vec<u8>);

fn fine(body: &Value) -> Answer {
    (200, String::new(), body.to_string().into_bytes())
}

fn envelope(data: &Value) -> Answer {
    fine(&json!({"meta": {"rc": "ok"}, "data": data}))
}

fn success(data: &Value) -> Answer {
    fine(&json!({"code": "SUCCESS", "msg": "success", "data": data}))
}

impl Mind {
    fn cookie(request: &Request) -> Option<&str> {
        let mut cookies = request.headers.get("cookie")?.split("; ");
        cookies.find_map(|cookie| cookie.strip_prefix("UOS_TOKEN="))
    }

    /// Whether this one may ask for that.
    fn is_known(&self, request: &Request) -> bool {
        let header = |name: &str| request.headers.get(name).map(String::as_str);
        if request.path.starts_with("/api/v1/developer/") {
            return header("authorization") == Some(&format!("Bearer {TOKEN}"));
        }
        let has_key = header("x-api-key") == Some(KEY);
        let cookie = Self::cookie(request);
        let has_session = cookie.is_some_and(|cookie| self.sessions.lock().contains(cookie));
        if request.path.starts_with("/proxy/protect/integration/") {
            has_key
        } else if request.path.starts_with("/proxy/protect/") {
            has_session
        } else {
            has_key || has_session
        }
    }

    fn sign_in(&self, body: &Value) -> Answer {
        if body["username"] != NAME || body["password"] != *self.password.lock() {
            return (403, String::new(), b"{}".to_vec());
        }
        let number = self.number.fetch_add(1, Ordering::SeqCst);
        let cookie = format!("session-{number}");
        self.sessions.lock().insert(cookie.clone());
        let headers = format!(
            "set-cookie: UOS_TOKEN={cookie}; path=/; secure; httponly\r\n\
             x-csrf-token: csrf-{cookie}\r\n"
        );
        (200, headers, b"{}".to_vec())
    }

    fn answer(&self, request: &Request, body: &Value) -> Answer {
        let path = request.path.split('?').next().unwrap_or_default();
        if path == "/api/auth/login" {
            return self.sign_in(body);
        }
        if !self.is_known(request) || is_elsewhere(path) {
            return (401, String::new(), b"{}".to_vec());
        }
        if path == "/proxy/network/api/self/sites" {
            let site = json!({"_id": "site-1", "name": "default", "desc": "Home", "role": "admin"});
            return envelope(&json!([site]));
        }
        // Whoever changes something has to have the token of the session.
        if let (true, Some(cookie)) = (request.method != "GET", Self::cookie(request)) {
            if request.headers.get("x-csrf-token") != Some(&format!("csrf-{cookie}")) {
                return (403, String::new(), b"{}".to_vec());
            }
        }
        if let Some(path) = path.strip_prefix("/proxy/network/api/s/default/") {
            return self.answer_network(&request.method, path, body);
        }
        if let Some(path) = path.strip_prefix("/proxy/protect/api/") {
            return self.answer_protect(&request.method, path, body);
        }
        let things = self.things.lock();
        if let Some(path) = path.strip_prefix("/proxy/protect/integration/v1/") {
            return match path {
                "cameras" => fine(&json!(things.cameras)),
                _ if path.ends_with("/snapshot") => (200, String::new(), things.picture.clone()),
                _ => (404, String::new(), b"{}".to_vec()),
            };
        }
        match path.strip_prefix("/api/v1/developer/").unwrap_or_default() {
            "doors" => success(&json!(things.doors)),
            "devices" => success(&json!([things.readers])),
            opened if opened.ends_with("/unlock") => {
                drop(things);
                let door = opened.split('/').nth(1).unwrap_or_default();
                if *self.obeys.lock() {
                    self.door(door, &json!({"lock": "unlocked"}));
                }
                success(&json!("success"))
            }
            _ => (404, String::new(), b"{}".to_vec()),
        }
    }

    /// The state of a door has changed.
    pub fn door(&self, id: &str, state: &Value) {
        {
            let mut things = self.things.lock();
            for door in things.doors.iter_mut().filter(|door| door["id"] == id) {
                match state["lock"].as_str() {
                    Some("locked") => door["door_lock_relay_status"] = json!("lock"),
                    Some(_) => door["door_lock_relay_status"] = json!("unlock"),
                    None => {}
                }
                if state["dps"].is_string() {
                    door["door_position_status"] = state["dps"].clone();
                }
            }
        }
        let data = json!({"id": id, "location_type": "door", "state": state});
        self.access("access.data.device.location_update_v2", &data);
    }

    fn answer_network(&self, method: &str, path: &str, body: &Value) -> Answer {
        if method == "GET" {
            let things = self.things.lock();
            return match path {
                "stat/sta" => envelope(&json!(things.active)),
                "rest/user" => envelope(&json!(things.known)),
                "rest/wlanconf" => envelope(&json!(things.wifi)),
                _ => (404, String::new(), b"{}".to_vec()),
            };
        }
        if !*self.obeys.lock() {
            return envelope(&json!([]));
        }
        if let Some(id) = path.strip_prefix("rest/wlanconf/") {
            let mut changed = Vec::new();
            for wifi in &mut self.things.lock().wifi {
                if wifi["_id"] == id {
                    wifi["enabled"] = body["enabled"].clone();
                    changed.push(wifi.clone());
                }
            }
            for wifi in &changed {
                self.network("wlanconf:sync", wifi);
            }
        }
        // Like a new console, it says nothing by itself about a pause.
        let is_paused = body["cmd"] == "block-sta";
        for client in &mut self.things.lock().known {
            if client["mac"] == body["mac"] {
                client["blocked"] = json!(is_paused);
            }
        }
        envelope(&json!([]))
    }

    /// Have `body` in a camera, `None` if there is no such camera.
    fn change_camera(&self, id: &str, body: &Value) -> Option<Value> {
        let mut things = self.things.lock();
        let camera = things
            .cameras
            .iter_mut()
            .find(|camera| camera["id"] == id)?;
        for (name, value) in body.as_object().into_iter().flatten() {
            if value.is_object() {
                for (inner, value) in value.as_object().into_iter().flatten() {
                    camera[name][inner] = value.clone();
                }
            } else {
                camera[name] = value.clone();
            }
        }
        let camera = camera.clone();
        drop(things);
        Some(camera)
    }

    fn answer_protect(&self, method: &str, path: &str, body: &Value) -> Answer {
        if path == "bootstrap" {
            let things = self.things.lock();
            return fine(&json!({
                "lastUpdateId": "u-1", "nvr": things.nvr, "cameras": things.cameras,
            }));
        }
        if path.ends_with("/snapshot") {
            return (200, String::new(), self.things.lock().picture.clone());
        }
        let is_done = *self.obeys.lock();
        let id = path.strip_prefix("cameras/").unwrap_or_default();
        let changes = if is_done { body } else { &Value::Null };
        match self.change_camera(id, changes) {
            Some(camera) if method == "PATCH" => {
                if is_done {
                    self.protect("update", "camera", id, body);
                }
                fine(&camera)
            }
            _ => (404, String::new(), b"{}".to_vec()),
        }
    }
}

/// The time of a clock that is this many seconds ahead, as it stands in an
/// answer (RFC 9110, 5.6.7).
fn date(ahead: i64) -> Result<String, TestError> {
    let form = format_description!(
        "[weekday repr:short], [day] [month repr:short] [year] [hour]:[minute]:[second] GMT"
    );
    let time = OffsetDateTime::now_utc() + time::Duration::seconds(ahead);
    Ok(time.format(form)?)
}

/// The time by the clock of the console, in seconds since 1970, some seconds
/// ago.
pub fn seconds_ago(seconds: u64) -> u64 {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH);
    let now = now.unwrap_or(Duration::ZERO).as_secs();
    now.saturating_sub(seconds)
}
