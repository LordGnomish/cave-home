// SPDX-License-Identifier: Apache-2.0
//! A device of the second generation or later, for the tests: `/shelly` over
//! HTTP, and JSON-RPC over a WebSocket at `/rpc`.

use crate::support::{TestError, TestResult, own_address, within};
use cave_home_shelly::{Password, ShellyDevice};
use futures::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde_json::{Map, Value, json};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{Notify, broadcast};
use tokio::task::{JoinHandle, JoinSet};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;

/// What a device is, how it is set up and how it is.
#[derive(Clone, Default)]
pub struct Model {
    pub info: Value,
    pub config: Value,
    pub status: Value,
    /// What `Shelly.GetComponents` says, in pages of so many.
    pub components: Vec<Value>,
    pub page: usize,
    pub password: Option<String>,
    /// How it answers a method instead of doing it.
    pub answers: BTreeMap<String, Fault>,
    /// The only nonce it takes, and how often it was used.
    nonce: u64,
    count: u64,
    /// How many of the next calls with the right password come too late for the
    /// nonce, and how many are too many for it, as with software 2.0.
    pub late: u32,
    pub hurried: u32,
}

/// What can be wrong with an answer.
#[derive(Clone)]
pub enum Fault {
    /// It does not take the command.
    Error(i64, &'static str),
    /// It answers so much later.
    Slow(Duration),
    /// It never answers.
    Never,
    /// It says this, which is no answer.
    Raw(String),
    /// This is its answer, whatever it knows.
    Says(Value),
    /// It hangs up.
    HangUp,
}

impl Model {
    /// A device with this MAC address and nothing connected to it.
    pub fn new(kind: &str, model: &str, mac: &str) -> Self {
        let id = format!("{kind}-{}", mac.to_lowercase());
        Self {
            info: json!({
                "name": null, "id": id, "mac": mac, "slot": 0, "model": model, "gen": 2,
                "fw_id": "20241011-114449/1.4.4-g6d2a586", "ver": "1.4.4", "app": kind,
                "auth_en": false, "auth_domain": null,
            }),
            config: json!({
                "sys": {"device": {"name": null, "mac": mac}, "ui_data": {}, "cfg_rev": 11},
                "ws": {"enable": false, "server": null, "ssl_ca": "ca.pem"},
            }),
            status: json!({
                "sys": {
                    "mac": mac, "restart_required": false, "uptime": 4000, "cfg_rev": 11,
                    "available_updates": {},
                },
                "wifi": {"sta_ip": "192.0.2.20", "status": "got ip", "rssi": -61},
            }),
            components: Vec::new(),
            page: 5,
            password: None,
            answers: BTreeMap::new(),
            nonce: 1_700_000_000,
            count: 0,
            late: 0,
            hurried: 0,
        }
    }

    /// The same with a name that somebody has given it.
    pub fn called(mut self, name: &str) -> Self {
        self.config["sys"]["device"]["name"] = json!(name);
        self
    }

    /// The same with one more component.
    pub fn having(mut self, key: &str, config: Value, status: Value) -> Self {
        let id = key
            .split_once(':')
            .and_then(|(_, id)| id.parse::<u64>().ok());
        for (all, mut one) in [(&mut self.config, config), (&mut self.status, status)] {
            if let Some(id) = id {
                one["id"] = json!(id);
            }
            all[key] = one;
        }
        self
    }

    pub fn locked(mut self, password: &str) -> Self {
        self.info["auth_en"] = json!(true);
        self.info["auth_domain"] = self.info["id"].clone();
        self.password = Some(password.to_owned());
        self
    }

    fn id(&self) -> String {
        self.info["id"].as_str().unwrap_or_default().to_owned()
    }
}

/// What the parts of a device share.
struct Inner {
    model: Mutex<Model>,
    /// What it was asked for: the method and its parameters.
    calls: Mutex<Vec<(String, Value)>>,
    asked: Notify,
    /// What it tells whoever is connected.
    tells: broadcast::Sender<Value>,
    /// How many lines have been opened.
    lines: Mutex<usize>,
}

/// A device on a port of this computer.
pub struct Modern {
    pub address: SocketAddr,
    inner: Arc<Inner>,
    running: Option<JoinHandle<()>>,
}

impl Modern {
    /// Give `model` some power.
    pub async fn plug_in(model: Model) -> Result<Self, TestError> {
        let listener = TcpListener::bind(own_address()).await?;
        let address = listener.local_addr()?;
        let inner = Arc::new(Inner {
            model: Mutex::new(model),
            calls: Mutex::default(),
            asked: Notify::new(),
            tells: broadcast::channel(256).0,
            lines: Mutex::new(0),
        });
        let running = Some(tokio::spawn(serve(listener, inner.clone())));
        Ok(Self {
            address,
            inner,
            running,
        })
    }

    /// What the hub is told about it.
    pub fn told(&self) -> Result<ShellyDevice, TestError> {
        let password = self.with(|model| model.password.clone());
        Ok(ShellyDevice {
            password: password.map(Password::new),
            ..ShellyDevice::from(
                self.address
                    .to_string()
                    .parse::<cave_home_shelly::Address>()?,
            )
        })
    }

    pub async fn unplug(&mut self) {
        if let Some(running) = self.running.take() {
            running.abort();
            let _ = running.await;
        }
    }

    /// Give it power again, at the same address.
    pub async fn plug_in_again(&mut self) -> TestResult {
        let address = self.address;
        let listener = within("the port of the device", async move {
            loop {
                if let Ok(listener) = TcpListener::bind(address).await {
                    return listener;
                }
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
        })
        .await?;
        self.running = Some(tokio::spawn(serve(listener, self.inner.clone())));
        Ok(())
    }

    /// Look at the model, or change it without telling anybody.
    pub fn with<T>(&self, look: impl FnOnce(&mut Model) -> T) -> T {
        look(&mut self.inner.model.lock())
    }

    /// Something has changed at the device itself: at the wall, say.
    pub fn changes(&self, key: &str, news: Value) {
        self.inner.changes(key, news);
    }

    /// Something has happened that is no state.
    pub fn happens(&self, event: Value) {
        let mut params = json!({"ts": 1_700_000_100.5});
        params["events"] = Value::Array(vec![event]);
        self.inner.tell("NotifyEvent", params);
    }

    /// Somebody presses the button at the input `id`.
    pub fn press(&self, id: u64, kind: &str) {
        let component = format!("input:{id}");
        self.happens(json!({
            "component": component, "id": id, "event": kind, "ts": 1_700_000_100.5,
        }));
    }

    /// Somebody changes the settings in the app.
    pub fn is_set_up(&self, change: impl FnOnce(&mut Model)) {
        let revision = self.with(|model| {
            change(model);
            let revision = model.config["sys"]["cfg_rev"].as_u64().unwrap_or_default() + 1;
            model.config["sys"]["cfg_rev"] = json!(revision);
            revision
        });
        self.happens(json!({
            "component": "sys", "event": "config_changed", "restart_required": false,
            "cfg_rev": revision, "ts": 1_700_000_100.5,
        }));
        self.changes("sys", json!({"cfg_rev": revision}));
    }

    /// Tell anything at all.
    pub fn tells(&self, frame: Value) {
        let _ = self.inner.tells.send(frame);
    }

    /// What it was asked for by this method.
    pub fn asked_for(&self, method: &str) -> Vec<Value> {
        let calls = self.inner.calls.lock().clone();
        let calls = calls.into_iter().filter(|(name, _)| name == method);
        calls.map(|(_, params)| params).collect()
    }

    /// Everything it was told to do: the method, and what goes with it.
    pub fn orders(&self) -> Vec<Value> {
        let mut calls = self.inner.calls.lock().clone();
        calls.retain(|(method, _)| {
            let (part, verb) = method.split_once('.').unwrap_or_default();
            !(part.is_empty()
                || ["Shelly", "Ws"].contains(&part)
                || ["Get", "List"]
                    .iter()
                    .any(|question| verb.starts_with(question)))
        });
        let orders = calls.into_iter();
        orders.map(|order| json!([order.0, order.1])).collect()
    }

    /// Wait until it was asked for `method` so many times.
    pub async fn is_asked(&self, method: &str, times: usize) -> TestResult {
        within(&format!("{times} times {method}"), async {
            loop {
                let asked = self.inner.asked.notified();
                if self.asked_for(method).len() >= times {
                    return;
                }
                asked.await;
            }
        })
        .await
    }

    pub fn lines(&self) -> usize {
        *self.inner.lines.lock()
    }

    /// Have it call the hub at `hub` when it wakes up, say how it is, and stay
    /// awake until `done`.
    pub async fn wakes_up(
        &self,
        hub: SocketAddr,
        done: impl Future<Output = TestResult> + Send,
    ) -> TestResult {
        let params = self.with(|model| model.status.clone());
        self.wakes_up_saying(hub, "NotifyFullStatus", params, done)
            .await
    }

    /// The same, and it begins with something else.
    pub async fn wakes_up_saying(
        &self,
        hub: SocketAddr,
        method: &str,
        mut params: Value,
        done: impl Future<Output = TestResult> + Send,
    ) -> TestResult {
        let mut line = self.calls(hub).await?;
        params["ts"] = json!(1_700_000_100.5);
        let id = self.with(|model| model.id());
        let mut first = json!({"src": id, "dst": "ws", "method": method});
        first["params"] = params;
        line.send(Message::Text(first.to_string().into())).await?;
        let talking = talk(line, self.inner.clone());
        tokio::select! {
            () = talking => Err("the hub has hung up".into()),
            done = done => done,
        }
    }

    /// A line to the hub, on which nothing has been said.
    pub async fn calls(&self, hub: SocketAddr) -> Result<WebSocketStream<TcpStream>, TestError> {
        let stream = TcpStream::connect(hub).await?;
        let url = format!("ws://{hub}/api/shelly/ws");
        Ok(tokio_tungstenite::client_async(url, stream).await?.0)
    }
}

impl Drop for Modern {
    fn drop(&mut self) {
        if let Some(running) = self.running.take() {
            running.abort();
        }
    }
}

impl Inner {
    fn tell(&self, method: &str, params: Value) {
        let id = self.model.lock().id();
        let mut frame = json!({"src": id, "dst": "cave-home", "method": method});
        frame["params"] = params;
        // Nobody may be connected.
        let _ = self.tells.send(frame);
    }

    fn changes(&self, key: &str, news: Value) {
        {
            let model = &mut *self.model.lock();
            let mut made = model.components.iter_mut();
            let made = made.find(|made| made["key"] == key);
            let status = made.map_or(&mut model.status[key], |made| &mut made["status"]);
            lay_over(status, &news);
        }
        let mut params = json!({"ts": 1_700_000_100.5});
        params[key] = news;
        self.tell("NotifyStatus", params);
    }

    /// Do what `method` says, and return the answer.
    fn does(&self, method: &str, params: &Value) -> Result<Value, (i64, String)> {
        let id = params["id"].as_u64().unwrap_or_default();
        let (part, verb) = method.split_once('.').unwrap_or_default();
        let key = format!("{}:{id}", part.to_lowercase());
        let is_there = |key: &str| {
            let model = self.model.lock();
            let mut made = model.components.iter();
            model.status[key].is_object() || made.any(|made| made["key"] == key)
        };
        match (part, verb) {
            ("Shelly", "GetDeviceInfo") => Ok(self.model.lock().info.clone()),
            ("Shelly", "GetConfig") => Ok(self.model.lock().config.clone()),
            ("Shelly", "GetStatus") => Ok(self.model.lock().status.clone()),
            ("Shelly", "GetComponents") => {
                let model = self.model.lock().clone();
                let offset = params["offset"].as_u64().unwrap_or_default();
                let offset = usize::try_from(offset).unwrap_or(usize::MAX);
                let page: Vec<&Value> = model
                    .components
                    .iter()
                    .skip(offset)
                    .take(model.page)
                    .collect();
                let total = model.components.len();
                let revision = &model.config["sys"]["cfg_rev"];
                Ok(json!({
                    "components": page, "cfg_rev": revision, "offset": offset, "total": total,
                }))
            }
            ("Shelly", "Reboot") => Ok(Value::Null),
            ("Button", "Trigger") if is_there(&key) => Ok(Value::Null),
            ("Ws", "SetConfig") => {
                lay_over(&mut self.model.lock().config["ws"], &params["config"]);
                Ok(json!({"restart_required": true}))
            }
            ("BluTrv", "GetRemoteConfig") => {
                let made = self.model.lock().components.clone();
                let valve = made.iter().find(|made| made["key"] == key);
                let is_on = valve.is_none_or(|made| made["remote"] != json!({"enable": false}));
                Ok(json!({"v": 1, "config": {"trv:0": {"id": 0, "enable": is_on}}}))
            }
            ("BluTRV", "Call") => {
                let target = params["params"]["target_C"].clone();
                self.changes(&format!("blutrv:{id}"), json!({"target_C": target}));
                Ok(Value::Null)
            }
            ("Thermostat", "SetConfig") => {
                let config = &params["config"];
                let key = format!("thermostat:{}", config["id"]);
                let mut news = config.clone();
                if let Some(news) = news.as_object_mut() {
                    news.remove("id");
                }
                self.changes(&key, news);
                Ok(json!({"restart_required": false}))
            }
            ("Cover", "GetStatus") if is_there(&key) => Ok(self.model.lock().status[&key].clone()),
            ("Cover", verb) if is_there(&key) => {
                self.moves(&key, verb, params);
                Ok(Value::Null)
            }
            (_, "Set") if is_there(&key) => {
                let mut news = Map::new();
                for (name, value) in params.as_object().into_iter().flatten() {
                    let is_fan = part == "Fan";
                    let name = if name == "on" && !is_fan {
                        "output"
                    } else {
                        name
                    };
                    if name != "id" && name != "transition_duration" {
                        news.insert(name.to_owned(), value.clone());
                    }
                }
                self.changes(&key, Value::Object(news));
                Ok(json!({"was_on": false}))
            }
            _ => Err((404, format!("No handler for {method}"))),
        }
    }

    /// A blind begins to move, and is in no hurry to arrive.
    fn moves(&self, key: &str, verb: &str, params: &Value) {
        let position = self.model.lock().status[key]["current_pos"].as_i64();
        let news = match verb {
            "Open" => json!({"state": "opening"}),
            "Close" => json!({"state": "closing"}),
            "Stop" => json!({"state": "stopped"}),
            _ if params["slat_pos"].is_i64() || params["slat_pos"].is_u64() => {
                json!({"slat_pos": params["slat_pos"]})
            }
            _ if params["pos"].as_i64() > position => json!({"state": "opening"}),
            _ => json!({"state": "closing"}),
        };
        self.changes(key, news);
    }

    /// The answer to the call `frame`, `None` if there is none.
    async fn answer(&self, frame: &Value) -> Option<String> {
        let method = frame["method"].as_str().unwrap_or_default();
        let (id, src) = (self.model.lock().id(), &frame["src"]);
        let refusal = |code: i64, message: &str| {
            let error = json!({"code": code, "message": message});
            Some(json!({"id": frame["id"], "src": id, "dst": src, "error": error}).to_string())
        };
        let fault = self.model.lock().answers.get(method).cloned();
        if let Some(Fault::Slow(pause)) = &fault {
            tokio::time::sleep(*pause).await;
        }
        if method != "Shelly.GetDeviceInfo" {
            if frame["auth"].is_object() && self.is_too_much() {
                return refusal(429, "Too Many Requests");
            }
            if let Some(challenge) = self.wants_password(&frame["auth"]) {
                return refusal(401, &challenge);
            }
        }
        self.calls
            .lock()
            .push((method.to_owned(), frame["params"].clone()));
        self.asked.notify_waiters();
        match fault {
            Some(Fault::Error(code, message)) => return refusal(code, message),
            Some(Fault::Never) => return None,
            Some(Fault::Raw(text)) => return Some(text),
            Some(Fault::Says(result)) => {
                let answer = json!({"id": frame["id"], "src": id, "dst": src, "result": result});
                return Some(answer.to_string());
            }
            Some(Fault::Slow(_) | Fault::HangUp) | None => {}
        }
        match self.does(method, &frame["params"]) {
            Ok(result) => Some(
                json!({"id": frame["id"], "src": id, "dst": src, "result": result}).to_string(),
            ),
            Err((code, message)) => refusal(code, &message),
        }
    }

    /// What it says to a call without the right password, `None` if it is the
    /// right one or if it has none.
    fn wants_password(&self, auth: &Value) -> Option<String> {
        let model = self.model.lock().clone();
        let password = model.password.clone()?;
        let (realm, nonce) = (model.id(), model.nonce);
        let text = |name: &str| auth[name].as_str().unwrap_or_default().to_owned();
        let count = u64::from_str_radix(&text("nc"), 16).unwrap_or_default();
        let secret = hash(&format!("admin:{realm}:{password}"));
        let what = hash("dummy_method:dummy_uri");
        let own = &auth["cnonce"];
        let right = hash(&format!(
            "{secret}:{nonce}:{}:{own}:auth:{what}",
            text("nc")
        ));
        let mut asked = json!({
            "auth_type": "digest", "nonce": nonce, "nc": 1, "realm": realm,
            "algorithm": "SHA-256",
        });
        // It takes each number once.
        if auth["nonce"] == json!(nonce) && text("response") == right && count > model.count {
            let mut model = self.model.lock();
            if model.late == 0 {
                model.count = count;
                return None;
            }
            model.late -= 1;
            model.forgets();
            asked["nonce"] = json!(model.nonce);
            drop(model);
            asked["stale"] = json!(true);
        }
        Some(asked.to_string())
    }

    /// Whether this call is one too many.
    fn is_too_much(&self) -> bool {
        let mut model = self.model.lock();
        let is_so = model.hurried > 0;
        model.hurried = model.hurried.saturating_sub(1);
        is_so
    }
}

impl Model {
    /// Forget the number it has given, as it does after an hour.
    pub const fn forgets(&mut self) {
        self.nonce += 1;
        self.count = 0;
    }
}

fn hash(text: &str) -> String {
    let bytes = Sha256::digest(text.as_bytes());
    let mut written = String::new();
    for byte in bytes {
        let _ = write!(written, "{byte:02x}");
    }
    written
}

fn lay_over(known: &mut Value, news: &Value) {
    match (known, news) {
        (Value::Object(known), Value::Object(news)) => {
            for (name, value) in news {
                lay_over(known.entry(name.clone()).or_insert(Value::Null), value);
            }
        }
        (known, news) => *known = news.clone(),
    }
}

async fn serve(listener: TcpListener, inner: Arc<Inner>) {
    let mut guests = JoinSet::new();
    while let Ok((stream, _)) = listener.accept().await {
        guests.spawn(receive(stream, inner.clone()));
    }
}

async fn receive(mut stream: TcpStream, inner: Arc<Inner>) {
    let mut head = [0; 16];
    loop {
        match stream.peek(&mut head).await {
            Ok(length) if length < 9 && length > 0 => tokio::task::yield_now().await,
            Ok(length) if length > 0 => break,
            _ => return,
        }
    }
    if head.starts_with(b"GET /rpc") {
        *inner.lines.lock() += 1;
        if let Ok(line) = tokio_tungstenite::accept_async(stream).await {
            talk(line, inner).await;
        }
        return;
    }
    let mut request = vec![0; 4096];
    let _ = stream.read(&mut request).await;
    inner
        .calls
        .lock()
        .push(("GET /shelly".to_owned(), Value::Null));
    inner.asked.notify_waiters();
    let fault = inner.model.lock().answers.get("GET /shelly").cloned();
    let body = match fault {
        Some(Fault::Raw(text)) => text,
        Some(Fault::Never) => return std::future::pending().await,
        _ => inner.model.lock().info.to_string(),
    };
    let length = body.len();
    let answer = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {length}\r\n\
         Connection: close\r\n\r\n{body}"
    );
    let _ = stream.write_all(answer.as_bytes()).await;
    let _ = stream.shutdown().await;
}

/// Answer what the other side asks and tell it what happens.
async fn talk(mut line: WebSocketStream<TcpStream>, inner: Arc<Inner>) {
    let mut tells = inner.tells.subscribe();
    let mut last = 0;
    loop {
        tokio::select! {
            biased;
            Ok(news) = tells.recv() => {
                if line.send(Message::Text(news.to_string().into())).await.is_err() {
                    return;
                }
            }
            said = line.next() => {
                let Some(Ok(said)) = said else {
                    return;
                };
                let Message::Text(text) = said else {
                    continue;
                };
                let frame: Value = serde_json::from_str(&text).unwrap_or_default();
                let method = frame["method"].as_str().unwrap_or_default().to_owned();
                let hangs_up = matches!(
                    inner.model.lock().answers.get(&method),
                    Some(Fault::HangUp)
                );
                // Each question has another number, or nobody could tell what is
                // the answer to what.
                let number = frame["id"].as_u64().unwrap_or_default();
                if hangs_up || number <= last {
                    return;
                }
                last = number;
                if let Some(answer) = inner.answer(&frame).await {
                    if line.send(Message::Text(answer.into())).await.is_err() {
                        return;
                    }
                }
            }
        }
    }
}
