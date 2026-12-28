// SPDX-License-Identifier: Apache-2.0
//! A device of the first generation, for the tests: HTTP with a password in
//! its simple form, and messages over UDP.

use crate::support::{TestError, TestResult, own_address, within};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use cave_home_shelly::{Address, Password, ShellyDevice};
use parking_lot::Mutex;
use serde_json::{Map, Value, json};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::Notify;
use tokio::task::{JoinHandle, JoinSet};

/// What a device is, how it is set up and how it is.
#[derive(Clone)]
pub struct Model {
    pub shelly: Value,
    pub settings: Value,
    pub status: Value,
    /// Its blocks with their values: the block, the name, the unit and what it
    /// says at the moment. The number of a value is its place in this list.
    pub values: Vec<(String, String, String, Value)>,
    pub password: Option<(&'static str, &'static str)>,
    /// Whether it answers a question in a message.
    pub answers_messages: bool,
    /// What is wrong with its answers over HTTP.
    pub fault: Option<Fault>,
}

#[derive(Clone)]
pub enum Fault {
    Never,
    /// It goes to sleep when it is asked for this.
    NeverFor(&'static str),
    Raw(String),
    /// It does not take a command.
    Refuses,
}

impl Model {
    pub fn new(model: &str, mac: &str) -> Self {
        let hostname = format!("shelly-{mac}");
        Self {
            shelly: json!({
                "type": model, "mac": mac, "auth": false,
                "fw": "20230913-112003/v1.14.0-gcb84623", "longid": 1,
            }),
            settings: json!({
                "device": {"type": model, "mac": mac, "hostname": hostname},
                "name": null, "coiot": {"enabled": true, "update_period": 15, "peer": ""},
            }),
            status: json!({
                "mac": mac,
                "update": {
                    "status": "idle", "has_update": false,
                    "old_version": "20230913-112003/v1.14.0-gcb84623",
                    "new_version": "20230913-112003/v1.14.0-gcb84623",
                },
                "uptime": 5000,
            }),
            values: Vec::new(),
            password: None,
            answers_messages: false,
            fault: None,
        }
    }

    pub fn called(mut self, name: &str) -> Self {
        self.settings["name"] = json!(name);
        self
    }

    pub fn having(mut self, block: &str, name: &str, unit: &str, value: Value) -> Self {
        let [block, name, unit] = [block, name, unit].map(str::to_owned);
        self.values.push((block, name, unit, value));
        self
    }

    fn mac(&self) -> &str {
        self.shelly["mac"].as_str().unwrap_or_default()
    }

    /// `/cit/d`
    fn description(&self) -> Value {
        let mut names: Vec<&str> = Vec::new();
        for (block, ..) in &self.values {
            if !names.contains(&block.as_str()) {
                names.push(block);
            }
        }
        let blocks: Vec<Value> = names
            .iter()
            .enumerate()
            .map(|(place, name)| json!({"I": place + 1, "D": name}))
            .collect();
        let values: Vec<Value> = self
            .values
            .iter()
            .enumerate()
            .map(|(place, (block, name, unit, _))| {
                let link = names
                    .iter()
                    .position(|one| one == block)
                    .map(|place| place + 1);
                json!({"I": 1000 + place, "T": "S", "D": name, "U": unit, "L": link})
            })
            .collect();
        json!({"blk": blocks, "sen": values})
    }

    /// `/cit/s`
    fn state(&self) -> Value {
        let values = self.values.iter().enumerate();
        let values: Vec<Value> = values
            .filter(|(_, (.., value))| !value.is_null())
            .map(|(place, (.., value))| json!([0, 1000 + place, value]))
            .collect();
        json!({"G": values})
    }

    /// Change the value `name` of `block`.
    pub fn set(&mut self, block: &str, name: &str, value: Value) {
        let mut values = self.values.iter_mut();
        if let Some(one) = values.find(|one| one.0 == block && one.1 == name) {
            one.3 = value;
        }
    }

    /// The message that says how it is, with the code `code`.
    fn message(&self, code: u8) -> Vec<u8> {
        let kind = self.shelly["type"].as_str().unwrap_or_default();
        let device = format!("{kind}#{}#2", self.mac());
        let mut bytes = vec![0x50, code, 0, 7, 0xb3];
        bytes.extend(b"cit\x01s");
        // The option 3332, which is 3321 after the one before: 269 and 3052.
        let length = u8::try_from(device.len()).unwrap_or(u8::MAX);
        if length < 13 {
            bytes.extend([0xe0 | length, 0x0b, 0xec]);
        } else {
            bytes.extend([0xed, 0x0b, 0xec, length - 13]);
        }
        bytes.extend(device.as_bytes());
        bytes.push(0xff);
        bytes.extend(self.state().to_string().as_bytes());
        bytes
    }

    /// Do what the path of a command says, and say how it is then.
    fn does(&mut self, path: &str, params: &[(String, String)]) -> Option<Value> {
        let (kind, channel) = path.trim_matches('/').split_once('/')?;
        let block = match kind {
            "color" | "white" => format!("light_{channel}"),
            "thermostat" => format!("sensor_{channel}"),
            kind => format!("{kind}_{channel}"),
        };
        let mut said = json!({});
        for (name, value) in params {
            let number = || json!(value.parse::<f64>().unwrap_or_default());
            let (field, value) = match (name.as_str(), value.as_str()) {
                ("turn", turn) => ("output", json!(turn == "on")),
                ("go", "to_pos") => ("roller", json!("open")),
                ("go", go) => ("roller", json!(go)),
                ("roller_pos", _) => ("rollerPos", number()),
                ("temp", _) => ("colorTemp", number()),
                ("target_t", _) => ("targetTemp", number()),
                ("mode", mode) => ("mode", json!(mode)),
                (name, _) => (name, number()),
            };
            self.set(&block, field, value);
        }
        for (one, name, _, value) in &self.values {
            let field = match name.as_str() {
                "output" => "ison",
                "colorTemp" => "temp",
                "roller" => "state",
                "rollerPos" => "current_pos",
                name => name,
            };
            if **one == block {
                said[field] = value.clone();
            }
        }
        // Its status says the same from now on.
        let (kind, number) = block.split_once('_')?;
        let list = &mut self.status[format!("{kind}s")];
        if let Some(one) = list.get_mut(number.parse::<usize>().ok()?) {
            for (field, value) in said.as_object()? {
                one[field] = value.clone();
            }
        }
        Some(said)
    }
}

struct Inner {
    model: Mutex<Model>,
    /// The paths it was asked for.
    asked: Mutex<Vec<String>>,
    news: Notify,
}

/// A device on a port of this computer.
pub struct Classic {
    pub address: SocketAddr,
    inner: Arc<Inner>,
    socket: Arc<UdpSocket>,
    running: Vec<JoinHandle<()>>,
}

impl Classic {
    pub async fn plug_in(model: Model) -> Result<Self, TestError> {
        Self::plug_in_at(&own_address().to_string(), model).await
    }

    pub async fn plug_in_at(address: &str, model: Model) -> Result<Self, TestError> {
        Self::plug_in_on(TcpListener::bind(address).await?, model).await
    }

    /// At a place that is kept free for it already.
    pub async fn plug_in_on(listener: TcpListener, model: Model) -> Result<Self, TestError> {
        let address = listener.local_addr()?;
        let socket = Arc::new(UdpSocket::bind((address.ip(), 0)).await?);
        let inner = Arc::new(Inner {
            model: Mutex::new(model),
            asked: Mutex::default(),
            news: Notify::new(),
        });
        let mut classic = Self {
            address,
            inner,
            socket,
            running: Vec::new(),
        };
        classic.run(listener);
        Ok(classic)
    }

    fn run(&mut self, listener: TcpListener) {
        self.running = vec![
            tokio::spawn(serve(listener, self.inner.clone())),
            tokio::spawn(answer(self.socket.clone(), self.inner.clone())),
        ];
    }

    /// What the hub is told about it.
    pub fn told(&self) -> Result<ShellyDevice, TestError> {
        let password = self.with(|model| model.password);
        Ok(ShellyDevice {
            password: password.map(|(user, secret)| Password {
                user: user.to_owned(),
                secret: secret.to_owned(),
            }),
            coiot_port: self.socket.local_addr()?.port(),
            ..ShellyDevice::from(self.address.to_string().parse::<Address>()?)
        })
    }

    pub async fn unplug(&mut self) {
        for running in self.running.drain(..) {
            running.abort();
            let _ = running.await;
        }
    }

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
        self.run(listener);
        Ok(())
    }

    pub fn with<T>(&self, look: impl FnOnce(&mut Model) -> T) -> T {
        look(&mut self.inner.model.lock())
    }

    /// Tell the hub, by itself, how it is.
    pub async fn tells(&self, hub: SocketAddr) -> TestResult {
        let message = self.with(|model| model.message(30));
        self.socket.send_to(&message, hub).await?;
        Ok(())
    }

    /// Send anything at all.
    pub async fn sends(&self, bytes: &[u8], hub: SocketAddr) -> TestResult {
        self.socket.send_to(bytes, hub).await?;
        Ok(())
    }

    /// The paths it was asked for that begin with `start`.
    pub fn asked_for(&self, start: &str) -> Vec<String> {
        let mut asked = self.inner.asked.lock().clone();
        asked.retain(|path| path.starts_with(start));
        asked
    }

    /// Everything it was told to do: the path, and what goes with it.
    pub fn orders(&self) -> Vec<Value> {
        let mut asked = self.inner.asked.lock().clone();
        asked.retain(|path| {
            let questions = ["/shelly", "/settings", "/status", "/cit"];
            !questions.iter().any(|question| path.starts_with(question))
        });
        let orders = asked.iter().map(|order| {
            let (path, params) = order.split_once('?').unwrap_or((order, ""));
            let params = params.split('&').filter_map(|param| param.split_once('='));
            let params: Map<String, Value> = params
                .map(|(name, value)| (name.to_owned(), json!(value)))
                .collect();
            json!([path.trim_start_matches('/'), params])
        });
        orders.collect()
    }

    pub async fn is_asked(&self, start: &str, times: usize) -> TestResult {
        within(&format!("{times} times {start}"), async {
            loop {
                let news = self.inner.news.notified();
                if self.asked_for(start).len() >= times {
                    return;
                }
                news.await;
            }
        })
        .await
    }
}

impl Drop for Classic {
    fn drop(&mut self) {
        for running in &self.running {
            running.abort();
        }
    }
}

/// Answer questions in messages.
async fn answer(socket: Arc<UdpSocket>, inner: Arc<Inner>) {
    let mut question = [0; 256];
    while let Ok((length, from)) = socket.recv_from(&mut question).await {
        // What aioshelly sends.
        let is_one = question[..length] == *b"\x50\x01\x00\x0a\xb3cit\x01s\xff\x00";
        let message = {
            let model = inner.model.lock();
            (is_one && model.answers_messages).then(|| model.message(69))
        };
        if let Some(message) = message {
            let _ = socket.send_to(&message, from).await;
        }
    }
}

async fn serve(listener: TcpListener, inner: Arc<Inner>) {
    let mut guests = JoinSet::new();
    while let Ok((stream, _)) = listener.accept().await {
        guests.spawn(receive(stream, inner.clone()));
    }
}

async fn receive(mut stream: TcpStream, inner: Arc<Inner>) {
    let mut request = Vec::new();
    while !request.ends_with(b"\r\n\r\n") {
        let mut some = [0; 1024];
        match stream.read(&mut some).await {
            Ok(length) if length > 0 => request.extend(&some[..length]),
            _ => return,
        }
    }
    let request = String::from_utf8_lossy(&request).into_owned();
    let path = request.split(' ').nth(1).unwrap_or_default().to_owned();
    inner.asked.lock().push(path.clone());
    inner.news.notify_waiters();
    let fault = inner.model.lock().fault.clone();
    let (status, body) = match fault {
        Some(Fault::Never) => return std::future::pending().await,
        Some(Fault::NeverFor(what)) if path == what => return std::future::pending().await,
        Some(Fault::Raw(text)) => ("200 OK", text),
        _ => reply(&mut inner.model.lock(), &path, &request),
    };
    let length = body.len();
    let answer = format!(
        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {length}\r\n\
         Connection: close\r\n\r\n{body}"
    );
    let _ = stream.write_all(answer.as_bytes()).await;
    let _ = stream.shutdown().await;
}

fn reply(model: &mut Model, path: &str, request: &str) -> (&'static str, String) {
    let (name, params) = path.split_once('?').unwrap_or((path, ""));
    if let Some((user, secret)) = model.password.filter(|_| name != "/shelly") {
        let right = STANDARD.encode(format!("{user}:{secret}"));
        let mut lines = request.lines().filter_map(|line| line.split_once(": "));
        let is_right = lines.any(|(name, value)| {
            name.eq_ignore_ascii_case("authorization") && value == format!("Basic {right}")
        });
        if !is_right {
            return ("401 Unauthorized", "401 Unauthorized".to_owned());
        }
    }
    let params: Vec<(String, String)> = params
        .split('&')
        .filter_map(|param| param.split_once('='))
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    let said = match name {
        "/shelly" => Some(model.shelly.clone()),
        "/settings" => Some(model.settings.clone()),
        "/status" => Some(model.status.clone()),
        "/cit/d" => Some(model.description()),
        _ if matches!(model.fault, Some(Fault::Refuses)) => None,
        name => model.does(name, &params),
    };
    said.map_or_else(
        || ("400 Bad Request", "Bad request!".to_owned()),
        |said| ("200 OK", said.to_string()),
    )
}
