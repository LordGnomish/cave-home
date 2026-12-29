// SPDX-License-Identifier: Apache-2.0
//! A small Hue bridge for the tests: HTTPS on 127.0.0.1 with a certificate of
//! its own, the button, the resources, commands and the event stream.

use super::support::TestError;
use crate::tls;
use crate::v2::events::{EventType, HueEvent};
use crate::v2::state::Resources;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::future::{Ready, ready};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::broadcast;
use tokio::task::{JoinHandle, JoinSet};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;

/// The key the bridge gives out when its button has been pressed.
pub const KEY: &str = "example-key-of-the-test-bridge";
/// The id of the bridge as it says it itself.
pub const BRIDGE_ID: &str = "00005EFFFE005301";

/// How the bridge answers.
#[derive(Debug, Clone, Default)]
pub struct Manners {
    /// Somebody has pressed the button.
    pub pressed: bool,
    /// It is one of the first generation, without the second interface.
    pub old: bool,
    /// What it says about itself instead of what a bridge says.
    pub config: Option<String>,
    /// The key it gives out and knows, instead of [`KEY`].
    pub key: Option<String>,
    /// It does not know the key any more.
    pub forgotten: bool,
    /// It answers requests for everything with this.
    pub resources: Option<String>,
    /// It answers so many commands with "too many requests".
    pub busy: usize,
    /// It answers commands with this instead of obeying them.
    pub refusal: Option<(u16, Value)>,
    /// What it does with commands.
    pub obeys: Obeys,
    /// It says of a scene that it was chosen at this time.
    pub recalled: Option<String>,
    /// It waits so long before it answers a request for everything.
    pub delay: Duration,
}

/// What the bridge does with commands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Obeys {
    /// It does what it is told and says so in the event stream.
    #[default]
    Aloud,
    /// It does what it is told and does not say so.
    Silently,
    /// It never answers.
    Never,
}

/// A request that has reached the bridge.
#[derive(Debug, Clone)]
pub struct Seen {
    pub at: Instant,
    pub method: String,
    pub path: String,
    pub key: Option<String>,
    pub body: Value,
}

struct Inner {
    manners: Mutex<Manners>,
    resources: Mutex<Vec<Value>>,
    seen: Mutex<Vec<Seen>>,
    events: broadcast::Sender<String>,
}

pub struct TestBridge {
    inner: Arc<Inner>,
    address: SocketAddr,
    /// Bound without listening, so nobody else gets the port while it is away.
    held: TcpSocket,
    acceptor: TlsAcceptor,
    running: Option<JoinHandle<()>>,
}

impl TestBridge {
    /// Start a bridge that knows `resources`. It is there at once.
    pub fn start(resources: Vec<Value>) -> Ready<Result<Self, TestError>> {
        ready(Self::with(resources))
    }

    fn with(resources: Vec<Value>) -> Result<Self, TestError> {
        let inner = Arc::new(Inner {
            manners: Mutex::default(),
            resources: Mutex::new(resources),
            seen: Mutex::default(),
            events: broadcast::channel(1024).0,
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

    pub fn host(&self) -> String {
        self.address.to_string()
    }

    /// Have the bridge behave as `change` says.
    pub fn behave(&self, change: impl FnOnce(&mut Manners)) {
        change(&mut self.inner.manners.lock());
    }

    /// The requests that have reached it.
    pub fn seen(&self) -> Vec<Seen> {
        self.inner.seen.lock().clone()
    }

    /// The commands that have reached it.
    pub fn commands(&self) -> Vec<Seen> {
        let mut seen = self.seen();
        seen.retain(|request| request.method == "PUT");
        seen
    }

    /// Something happens at the bridge, and it says so: `data` of an event of
    /// the type `kind` (`add`, `update` or `delete`).
    pub fn happens(&self, kind: &str, data: &Value) -> Result<(), TestError> {
        self.inner.change(kind, data, true)
    }

    /// Something happens while nobody hears of it.
    pub fn happens_unheard(&self, kind: &str, data: &Value) -> Result<(), TestError> {
        self.inner.change(kind, data, false)
    }

    /// Send `text` in the event stream as it is.
    pub fn says(&self, text: &str) {
        let _ = self.inner.events.send(text.to_owned());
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

    /// The bridge has another address from now on.
    pub async fn moves(&mut self) -> Result<(), TestError> {
        self.goes_away().await;
        let (held, address) = hold_address()?;
        let listener = listener(address)?;
        self.address = address;
        self.held = held;
        let served = serve(listener, self.acceptor.clone(), self.inner.clone());
        self.running = Some(tokio::spawn(served));
        Ok(())
    }

    /// Another device is at the address of the bridge from now on.
    pub async fn is_replaced(&mut self) -> Result<(), TestError> {
        self.acceptor = new_certificate()?;
        self.comes_back().await
    }
}

impl Drop for TestBridge {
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

/// Listen at an address that the bridge is holding.
fn listener(address: SocketAddr) -> Result<TcpListener, TestError> {
    let socket = TcpSocket::new_v4()?;
    socket.set_reuseport(true)?;
    socket.bind(address)?;
    Ok(socket.listen(1024)?)
}

/// A certificate made for this bridge, by itself.
fn new_certificate() -> Result<TlsAcceptor, TestError> {
    let key = rcgen::KeyPair::generate()?;
    let mut about = rcgen::CertificateParams::new(Vec::new())?;
    about
        .distinguished_name
        .push(rcgen::DnType::CommonName, BRIDGE_ID.to_lowercase());
    let certificate = about.self_signed(&key)?;
    let key = PrivateKeyDer::try_from(key.serialize_der())?;
    let config = ServerConfig::builder_with_provider(tls::provider())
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

/// An answer: its status and its body.
type Answer = (u16, String);

impl Inner {
    async fn connection(&self, socket: TcpStream, acceptor: TlsAcceptor) -> Option<()> {
        let mut socket = acceptor.accept(socket).await.ok()?;
        let mut read = Vec::new();
        loop {
            let request = next_request(&mut socket, &mut read).await?;
            self.seen.lock().push(request.clone());
            if request.path == "/eventstream/clip/v2" && self.knows(&request) {
                return self.tell(&mut socket).await;
            }
            let (status, body) = self.answer(&request).await;
            let head = format!(
                "HTTP/1.1 {status} Example\r\nContent-Type: application/json\r\n\
                 Content-Length: {}\r\n\r\n",
                body.len()
            );
            socket.write_all(head.as_bytes()).await.ok()?;
            socket.write_all(body.as_bytes()).await.ok()?;
            socket.flush().await.ok()?;
        }
    }

    fn knows(&self, request: &Seen) -> bool {
        let manners = self.manners.lock();
        let key = manners.key.as_deref().unwrap_or(KEY);
        request.key.as_deref() == Some(key) && !manners.forgotten
    }

    async fn answer(&self, request: &Seen) -> Answer {
        let manners = self.manners.lock().clone();
        match (request.method.as_str(), request.path.as_str()) {
            ("GET", "/api/config") => {
                let config = json!({
                    "name": "Hue Bridge", "bridgeid": BRIDGE_ID, "modelid": "BSB002",
                    "swversion": "1968096020", "apiversion": "1.68.0",
                });
                (200, manners.config.unwrap_or_else(|| config.to_string()))
            }
            ("POST", "/api") if manners.pressed => {
                let key = manners.key.as_deref().unwrap_or(KEY);
                (200, json!([{"success": {"username": key}}]).to_string())
            }
            ("POST", "/api") => {
                let error =
                    json!({"type": 101, "address": "", "description": "link button not pressed"});
                (200, json!([{"error": error}]).to_string())
            }
            (_, path) if manners.old && path.starts_with("/clip/") => (404, "not found".to_owned()),
            _ if !self.knows(request) => (403, "forbidden".to_owned()),
            ("GET", "/clip/v2/resource") => {
                tokio::time::sleep(manners.delay).await;
                let known = self.resources.lock().clone();
                let everything = json!({"errors": [], "data": known}).to_string();
                (200, manners.resources.unwrap_or(everything))
            }
            ("GET", path) if path.starts_with("/clip/v2/resource/") => {
                let kind = path.trim_start_matches("/clip/v2/resource/");
                let mut known = self.resources.lock().clone();
                known.retain(|resource| resource["type"] == json!(kind));
                (200, json!({"errors": [], "data": known}).to_string())
            }
            ("PUT", path) => {
                if manners.obeys == Obeys::Never {
                    return std::future::pending().await;
                }
                if manners.busy > 0 {
                    self.manners.lock().busy -= 1;
                    return (429, String::new());
                }
                if let Some((status, body)) = manners.refusal {
                    return (status, body.to_string());
                }
                let mut told = request.body.clone();
                if let Some(time) = manners.recalled.filter(|_| told.get("recall").is_some()) {
                    told["status"] = json!({"active": "static", "last_recall": time});
                }
                self.obey(path, &told, manners.obeys == Obeys::Aloud)
            }
            _ => (
                404,
                json!({"errors": [{"description": "Not Found"}], "data": []}).to_string(),
            ),
        }
    }

    /// Do what a command says, as a bridge does it: say yes first and tell
    /// everybody afterwards. A group is all of its lamps.
    fn obey(&self, path: &str, body: &Value, aloud: bool) -> Answer {
        let nothing = || {
            (
                404,
                json!({"errors": [{"description": "Not Found"}]}).to_string(),
            )
        };
        let Some((kind, id)) = path
            .strip_prefix("/clip/v2/resource/")
            .and_then(|path| path.split_once('/'))
        else {
            return nothing();
        };
        let known = Resources::from_list(self.resources.lock().clone());
        if known.get(id).is_none() {
            return nothing();
        }
        let mut changes = vec![(id.to_owned(), kind)];
        changes.extend(lamps_of(&known, id).into_iter().map(|lamp| (lamp, "light")));
        for (id, kind) in changes {
            let mut change = body.clone();
            if kind == "light" {
                if let Some(warmth) = change.get_mut("color_temperature") {
                    warmth["mirek_valid"] = json!(true);
                } else if change.get("color").is_some() {
                    change["color_temperature"] = json!({"mirek_valid": false});
                }
            }
            // What it is told is an effect, and what it says is how it is.
            let begun = change["effects_v2"]["action"]["effect"].clone();
            if let Some(change) = change.as_object_mut() {
                change.remove("effects_v2");
                if begun.is_string() {
                    change.insert("effects".to_owned(), json!({ "effect": begun }));
                }
            }
            for name in ["effects", "timed_effects"] {
                if let Some(effect) = change.get(name).map(|told| told["effect"].clone()) {
                    change[name] = json!({ "status": effect });
                }
            }
            change["id"] = json!(id);
            change["type"] = json!(kind);
            let _ = self.change("update", &json!([change]), aloud);
        }
        (
            200,
            json!({"errors": [], "data": [{"rid": id, "rtype": kind}]}).to_string(),
        )
    }

    fn change(&self, kind: &str, data: &Value, aloud: bool) -> Result<(), TestError> {
        let event = json!({
            "id": "e", "creationtime": "2026-12-23T10:00:00Z", "type": kind, "data": data,
        });
        let known: HueEvent = serde_json::from_value(event.clone())?;
        {
            let mut resources = self.resources.lock();
            let mut store = Resources::from_list(resources.clone());
            let applied = store.apply(&known);
            for resource in resources.iter_mut() {
                let id = resource["id"].as_str().unwrap_or_default();
                if let Some(now) = store.get(id) {
                    *resource = now.clone();
                }
            }
            resources
                .retain(|resource| !applied.deleted.iter().any(|id| resource["id"] == json!(id)));
            if known.kind == EventType::ResourceAdded {
                resources.extend(known.data);
            }
        }
        if aloud {
            let _ = self
                .events
                .send(format!("id: 1:0\ndata: {}\n\n", json!([event])));
        }
        Ok(())
    }

    /// The event stream, until the connection ends.
    async fn tell(&self, socket: &mut (impl AsyncWriteExt + Unpin)) -> Option<()> {
        let mut events = self.events.subscribe();
        let head = "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\n\
                    Transfer-Encoding: chunked\r\n\r\n4\r\n: hi\r\n2\r\n\n\n\r\n";
        socket.write_all(head.as_bytes()).await.ok()?;
        socket.flush().await.ok()?;
        loop {
            let text = events.recv().await.ok()?;
            let chunk = format!("{:x}\r\n{text}\r\n", text.len());
            socket.write_all(chunk.as_bytes()).await.ok()?;
            socket.flush().await.ok()?;
        }
    }
}

/// The lamps of the room or the zone whose lamps together are `group`.
fn lamps_of(known: &Resources, group: &str) -> Vec<String> {
    let whole = known
        .get(group)
        .and_then(|group| known.get(group["owner"]["rid"].as_str()?));
    let children = whole.and_then(|whole| whole["children"].as_array());
    let children: Vec<&Value> = children.into_iter().flatten().map(|c| &c["rid"]).collect();
    known
        .of_type("light")
        .filter(|(id, lamp)| {
            children.contains(&&json!(id)) || children.contains(&&lamp["owner"]["rid"])
        })
        .map(|(id, _)| id.to_owned())
        .collect()
}

/// The next request of a connection. `read` is what has been read already.
async fn next_request(
    socket: &mut (impl AsyncReadExt + Unpin),
    read: &mut Vec<u8>,
) -> Option<Seen> {
    let end = loop {
        if let Some(end) = read.windows(4).position(|bytes| bytes == b"\r\n\r\n") {
            break end + 4;
        }
        if socket.read_buf(read).await.ok()? == 0 {
            return None;
        }
    };
    let head = String::from_utf8(read.drain(..end).collect()).ok()?;
    let mut lines = head.lines();
    let mut first = lines.next()?.split(' ');
    let (method, path) = (first.next()?.to_owned(), first.next()?.to_owned());
    let mut key = None;
    let mut length = 0;
    for (name, value) in lines.filter_map(|line| line.split_once(':')) {
        match name.to_lowercase().as_str() {
            "content-length" => length = value.trim().parse().ok()?,
            "hue-application-key" => key = Some(value.trim().to_owned()),
            _ => {}
        }
    }
    while read.len() < length {
        if socket.read_buf(read).await.ok()? == 0 {
            return None;
        }
    }
    let body: Vec<u8> = read.drain(..length).collect();
    Some(Seen {
        at: Instant::now(),
        method,
        path,
        key,
        body: serde_json::from_slice(&body).unwrap_or(Value::Null),
    })
}
