// SPDX-License-Identifier: Apache-2.0
//! A light strip for the tests: it answers over HTTP and tells of changes over
//! a WebSocket, as the public documentation says. What it says is our own.

use crate::support::{TestError, within};
use futures::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, broadcast, watch};
use tokio::task::{JoinHandle, JoinSet};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::handshake::derive_accept_key;
use tokio_tungstenite::tungstenite::protocol::Role;

/// What a strip says to everything on one path, whatever it is.
#[derive(Clone)]
pub enum Says {
    /// This, with this status.
    Text(u16, String),
    /// These bytes and nothing else, and then it closes the connection.
    Raw(Vec<u8>),
    /// Nothing, and it keeps the connection.
    Nothing,
    /// What it always says, after this time.
    Late(Duration),
    /// Nothing, and after this time it closes the connection.
    Gone(Duration),
}

/// What the strip is and does.
pub struct Model {
    pub state: Value,
    pub info: Value,
    pub effects: Value,
    pub palettes: Value,
    pub presets: Value,
    pub says: HashMap<&'static str, Says>,
    /// The same for one question each, in this order.
    pub says_once: Vec<(&'static str, Says)>,
    /// How often it says next on a line that its brightness is another one, all
    /// of it at once.
    pub babbles: usize,
    /// Whether it says after a command how it is, and not only that it is done.
    pub is_verbose: bool,
    /// Whether it tells the lines of what a command has changed.
    pub tells: bool,
    /// The brightness on its way to the new one, which it tells the lines before
    /// it answers a command. Then it tells them nothing more.
    pub tells_first: Option<u8>,
}

struct Shared {
    model: Mutex<Model>,
    /// What it tells of by itself.
    news: broadcast::Sender<String>,
    /// Everything it was asked for: method and path, and what was sent.
    asked: Mutex<Vec<(String, Value)>>,
    asked_now: Notify,
    /// Whether it answers commands. Until then they wait.
    answers: watch::Sender<bool>,
    /// How many commands it has worked on at the same time.
    at_once: Mutex<(usize, usize)>,
    /// How many lines are open, and have been.
    lines: watch::Sender<(usize, usize)>,
    hang_up: Notify,
}

/// A strip on 127.0.0.1.
pub struct Strip {
    pub address: SocketAddr,
    shared: Arc<Shared>,
    running: Option<JoinHandle<()>>,
}

/// A strip with one part: it is on, in orange, behind the television.
pub fn television() -> Model {
    Model {
        state: json!({
            "on": true, "bri": 128, "transition": 7, "ps": -1, "pl": -1,
            "nl": { "on": false, "dur": 60, "mode": 1, "tbri": 0, "rem": -1 },
            "seg": [part(0, 0, 60)],
        }),
        info: json!({
            "ver": "0.15.0", "vid": 2_412_100, "name": "Television", "mac": "00005e005301",
            "brand": "WLED", "product": "FOSS", "arch": "esp32", "ws": 0,
            "fxcount": 5, "palcount": 3, "fs": { "u": 12, "t": 983, "pmt": 1 },
            "leds": { "count": 60, "lc": 1, "seglc": [1], "maxseg": 32 },
        }),
        effects: json!(["Solid", "Blink", "RSVD", "Candle", "Sunrise"]),
        palettes: json!(["Default", "Sea", "Woods"]),
        presets: json!({ "0": {} }),
        says: HashMap::new(),
        says_once: Vec::new(),
        babbles: 0,
        is_verbose: true,
        tells: true,
        tells_first: None,
    }
}

/// A strip with two parts under the cupboards, each with white lights as well.
pub fn kitchen() -> Model {
    let mut model = television();
    model.state["seg"] = json!([part(0, 0, 30), part(1, 30, 60)]);
    model.state["seg"][1]["n"] = json!("Sink");
    model.info["name"] = json!("Kitchen");
    model.info["mac"] = json!("00005e005302");
    model.info["leds"]["seglc"] = json!([3, 7]);
    model.presets = json!({
        "0": {},
        "1": { "n": "Cooking", "on": true, "bri": 255 },
        "2": { "n": "Dinner", "on": true, "bri": 30 },
        "3": { "n": "Party", "playlist": { "ps": [1, 2], "dur": [50] } },
    });
    model
}

/// A part from one light to another.
pub fn part(id: u8, start: u16, stop: u16) -> Value {
    json!({
        "id": id, "start": start, "stop": stop, "len": stop - start, "on": true, "bri": 255,
        "col": [[255, 160, 0, 0], [0, 0, 0, 0], [0, 0, 0, 0]],
        "fx": 0, "sx": 100, "ix": 50, "pal": 0, "cct": 127, "sel": true, "rev": false, "mi": false,
    })
}

impl Model {
    /// Do what a message to `/json/state` asks for.
    fn change(&mut self, wanted: &Value) {
        if let Some(id) = wanted["ps"].as_i64() {
            let preset = self.presets[id.to_string()].clone();
            let is_list = !preset["playlist"].is_null();
            self.state["ps"] = if is_list {
                preset["playlist"]["ps"][0].clone()
            } else {
                json!(id)
            };
            self.state["pl"] = json!(if is_list { id } else { -1 });
            put(&mut self.state, &preset, &["on", "bri"]);
        }
        put(&mut self.state, wanted, &["on", "bri"]);
        put(&mut self.state["nl"], &wanted["nl"], &["on"]);
        for change in wanted["seg"].as_array().into_iter().flatten() {
            let parts = self.state["seg"].as_array_mut().into_iter().flatten();
            for part in parts.filter(|part| part["id"] == change["id"]) {
                let fields = ["on", "bri", "fx", "sx", "ix", "pal", "cct", "n"];
                put(part, change, &fields);
                if let Some(color) = change["col"].get(0) {
                    part["col"][0] = color.clone();
                }
            }
        }
    }

    fn report(&self) -> String {
        json!({ "state": self.state, "info": self.info }).to_string()
    }

    /// What it tells the lines before it answers a command, if it does that.
    fn on_its_way(&mut self) -> Option<String> {
        let brightness = self.tells_first?;
        self.tells = false;
        self.change(&json!({ "bri": brightness }));
        Some(self.report())
    }

    /// What it says now on `path`, if that is not the usual.
    fn says_now(&mut self, path: &str) -> Option<Says> {
        let once = self.says_once.iter().position(|(on, _)| *on == path);
        let once = once.map(|place| self.says_once.remove(place).1);
        once.or_else(|| self.says.get(path).cloned())
    }
}

/// Have the `fields` that are in `from` in `to`.
fn put(to: &mut Value, from: &Value, fields: &[&str]) {
    for field in fields {
        if let Some(value) = from.get(field) {
            to[*field] = value.clone();
        }
    }
}

impl Strip {
    /// A strip that has power.
    pub async fn plug_in(model: Model) -> io::Result<Self> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let mut strip = Self {
            address: listener.local_addr()?,
            shared: Arc::new(Shared {
                model: Mutex::new(model),
                news: broadcast::channel(64).0,
                asked: Mutex::default(),
                asked_now: Notify::new(),
                answers: watch::channel(true).0,
                at_once: Mutex::default(),
                lines: watch::channel((0, 0)).0,
                hang_up: Notify::new(),
            }),
            running: None,
        };
        strip.run(listener);
        Ok(strip)
    }

    fn run(&mut self, listener: TcpListener) {
        let shared = self.shared.clone();
        self.running = Some(tokio::spawn(async move {
            let mut connections = JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                connections.spawn(serve(shared.clone(), stream));
                while connections.try_join_next().is_some() {}
            }
        }));
    }

    /// Take its power.
    pub async fn unplug(&mut self) {
        if let Some(running) = self.running.take() {
            running.abort();
            let _ = running.await;
        }
    }

    /// Give it power again, in the same place.
    pub async fn plug_in_again(&mut self) -> Result<(), TestError> {
        let address = self.address;
        // The system may need a moment to give the place back.
        let listener = within("the same place", async {
            loop {
                match TcpListener::bind(address).await {
                    Ok(listener) => return listener,
                    Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
                }
            }
        })
        .await?;
        self.run(listener);
        Ok(())
    }

    /// Look at the strip, or change what it is, and tell nobody.
    pub fn with<T>(&self, look: impl FnOnce(&mut Model) -> T) -> T {
        look(&mut self.shared.model.lock())
    }

    /// Somebody changes it in the app: all lines hear of it.
    pub fn app(&self, change: impl FnOnce(&mut Model)) {
        let report = self.with(|model| {
            change(model);
            model.report()
        });
        self.tell(&report);
    }

    /// Say this on all lines.
    pub fn tell(&self, text: &str) {
        let _ = self.shared.news.send(text.to_owned());
    }

    /// Everything on `path` is answered with this from now on.
    pub fn says(&self, path: &'static str, says: Says) {
        self.with(|model| model.says.insert(path, says));
    }

    /// The next question on `path` is answered with this, the one after it as
    /// usual.
    pub fn says_once(&self, path: &'static str, says: Says) {
        self.with(|model| model.says_once.push((path, says)));
    }

    /// Answer as usual again.
    pub fn is_well(&self) {
        self.with(|model| model.says.clear());
    }

    /// Commands wait from now on, or are answered.
    pub fn answers_commands(&self, answers: bool) {
        self.shared.answers.send_replace(answers);
    }

    /// Close every line.
    pub fn hang_up(&self) {
        self.shared.hang_up.notify_waiters();
    }

    /// Wait until there have been `count` lines and one of them is open.
    pub async fn line(&self, count: usize) -> Result<(), TestError> {
        let mut lines = self.shared.lines.subscribe();
        within("a line", async {
            let is_open = |lines: &(usize, usize)| lines.0 > 0 && lines.1 >= count;
            lines.wait_for(is_open).await.map(|_| ())
        })
        .await??;
        Ok(())
    }

    /// How many lines there have been.
    pub fn lines(&self) -> usize {
        self.shared.lines.borrow().1
    }

    /// Everything it was asked for, in this order.
    pub fn asked(&self) -> Vec<String> {
        let asked = self.shared.asked.lock();
        asked.iter().map(|(what, _)| what.clone()).collect()
    }

    /// How often it was asked for `what`, `GET /json/si` say.
    pub fn times(&self, what: &str) -> usize {
        let asked = self.shared.asked.lock();
        asked.iter().filter(|(asked, _)| asked == what).count()
    }

    /// What it was told, in this order. Every command asks for the state.
    pub fn commands(&self) -> Vec<Value> {
        let mut asked = self.shared.asked.lock().clone();
        asked.retain(|(what, _)| what == "POST /json/state");
        asked.into_iter().map(|(_, body)| body).collect()
    }

    /// Wait until it was asked for `what` this often.
    pub async fn is_asked(&self, what: &str, times: usize) -> Result<(), TestError> {
        within(&format!("{what} for the {times}. time"), async {
            loop {
                let next = self.shared.asked_now.notified();
                if self.times(what) >= times {
                    return;
                }
                next.await;
            }
        })
        .await
    }

    /// The most commands it has worked on at the same time.
    pub fn most_at_once(&self) -> usize {
        self.shared.at_once.lock().1
    }
}

impl Drop for Strip {
    fn drop(&mut self) {
        if let Some(running) = self.running.take() {
            running.abort();
        }
    }
}

/// One connection: one question, or a line.
async fn serve(shared: Arc<Shared>, mut stream: TcpStream) -> Option<()> {
    let (head, body) = question(&mut stream).await?;
    let mut words = head.split_whitespace();
    let (method, path) = (words.next()?, words.next()?);
    let body: Value = serde_json::from_slice(&body).unwrap_or(Value::Null);
    let what = format!("{method} {path}");
    shared.asked.lock().push((what.clone(), body.clone()));
    shared.asked_now.notify_waiters();
    let own = stream.local_addr().ok()?.to_string();
    if header(&head, "host") != Some(&*own) {
        return write(&mut stream, 400, "somebody else").await;
    }
    // It has room for a few connections, and the home is to leave them free.
    let is_line = path == "/ws";
    if !is_line && header(&head, "connection") != Some("close") {
        return write(&mut stream, 400, "close it").await;
    }
    let says = shared.model.lock().says_now(path);
    match says {
        Some(Says::Text(status, text)) => return write(&mut stream, status, &text).await,
        Some(Says::Raw(bytes)) => return stream.write_all(&bytes).await.ok(),
        Some(Says::Nothing) => std::future::pending().await,
        Some(Says::Late(time)) => tokio::time::sleep(time).await,
        Some(Says::Gone(time)) => {
            tokio::time::sleep(time).await;
            return None;
        }
        None => {}
    }
    let answer = match &*what {
        "GET /ws" => return line(&shared, stream, &head).await,
        "POST /json/state" => command(&shared, &body).await?,
        "GET /json/si" => shared.model.lock().report(),
        "GET /json/eff" => shared.model.lock().effects.to_string(),
        "GET /json/pal" => shared.model.lock().palettes.to_string(),
        "GET /presets.json" => shared.model.lock().presets.to_string(),
        _ => return write(&mut stream, 404, "no such page").await,
    };
    write(&mut stream, 200, &answer).await
}

/// The first lines of a question, and what is behind them.
async fn question(stream: &mut TcpStream) -> Option<(String, Vec<u8>)> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        head.push(stream.read_u8().await.ok()?);
    }
    let head = String::from_utf8(head).ok()?;
    let length = header(&head, "content-length").and_then(|length| length.parse().ok());
    let mut body = vec![0; length.unwrap_or(0)];
    stream.read_exact(&mut body).await.ok()?;
    Some((head, body))
}

fn header<'a>(head: &'a str, name: &str) -> Option<&'a str> {
    let mut fields = head.lines().filter_map(|line| line.split_once(':'));
    let (_, value) = fields.find(|(field, _)| field.eq_ignore_ascii_case(name))?;
    Some(value.trim())
}

async fn write(stream: &mut TcpStream, status: u16, text: &str) -> Option<()> {
    let head = format!(
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
        text.len()
    );
    stream.write_all(head.as_bytes()).await.ok()?;
    stream.write_all(text.as_bytes()).await.ok()
}

/// Do what `body` asks for, when it may, and return the answer.
async fn command(shared: &Shared, body: &Value) -> Option<String> {
    {
        let mut at_once = shared.at_once.lock();
        at_once.0 += 1;
        at_once.1 = at_once.1.max(at_once.0);
    }
    let mut answers = shared.answers.subscribe();
    answers.wait_for(|answers| *answers).await.ok()?;
    shared.at_once.lock().0 -= 1;
    let on_its_way = shared.model.lock().on_its_way();
    if let Some(report) = on_its_way {
        let _ = shared.news.send(report);
        // The lines have said it when this goes on.
        for _ in 0..10 {
            tokio::task::yield_now().await;
        }
    }
    let (report, answer, tells) = {
        let mut model = shared.model.lock();
        model.change(body);
        let is_verbose = model.is_verbose && body["v"] == json!(true);
        let state = model.state.to_string();
        let done = r#"{"success":true}"#.to_owned();
        let answer = if is_verbose { state } else { done };
        (model.report(), answer, model.tells)
    };
    if tells {
        let _ = shared.news.send(report);
    }
    Some(answer)
}

/// A line on which the strip tells of changes.
async fn line(shared: &Shared, mut stream: TcpStream, head: &str) -> Option<()> {
    let key = derive_accept_key(header(head, "sec-websocket-key")?.as_bytes());
    let answer = format!(
        "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
         Sec-WebSocket-Accept: {key}\r\n\r\n"
    );
    stream.write_all(answer.as_bytes()).await.ok()?;
    let mut line = WebSocketStream::from_raw_socket(stream, Role::Server, None).await;
    let mut news = shared.news.subscribe();
    let _open = Open::new(shared);
    let first = shared.model.lock().report();
    line.send(Message::Text(first)).await.ok()?;
    loop {
        let babbles = std::mem::take(&mut shared.model.lock().babbles);
        let says = [1, 2].map(|brightness| {
            let state = json!({ "state": { "on": true, "bri": brightness } });
            Message::Text(state.to_string())
        });
        for one in says.iter().cycle().take(babbles) {
            line.feed(one.clone()).await.ok()?;
        }
        line.flush().await.ok()?;
        let says = tokio::select! {
            () = shared.hang_up.notified() => {
                return line.close(None).await.ok();
            }
            said = news.recv() => said.ok()?,
            question = line.next() => {
                let Message::Text(question) = question?.ok()? else {
                    continue;
                };
                shared.asked.lock().push((format!("line {question}"), Value::Null));
                shared.asked_now.notify_waiters();
                let model = shared.model.lock();
                match model.says.get("line") {
                    Some(Says::Nothing) => continue,
                    Some(Says::Text(_, text)) => text.clone(),
                    _ => model.report(),
                }
            }
        };
        line.send(Message::Text(says)).await.ok()?;
    }
}

/// Counts a line for as long as it is open.
struct Open<'a>(&'a Shared);

impl<'a> Open<'a> {
    fn new(shared: &'a Shared) -> Self {
        shared.lines.send_modify(|lines| {
            lines.0 += 1;
            lines.1 += 1;
        });
        Self(shared)
    }
}

impl Drop for Open<'_> {
    fn drop(&mut self) {
        self.0.lines.send_modify(|lines| lines.0 -= 1);
    }
}

/// `count` strips with one part, each with an address and a name of its own.
pub async fn many(count: u8) -> io::Result<Vec<Strip>> {
    let mut strips = Vec::new();
    let mut macs = HashSet::new();
    for number in 1..=count {
        let mut model = television();
        let mac = format!("00005e0053{number:02x}");
        model.info["mac"] = json!(mac);
        model.info["name"] = json!(format!("Strip {number}"));
        assert!(macs.insert(mac));
        strips.push(Strip::plug_in(model).await?);
    }
    Ok(strips)
}
