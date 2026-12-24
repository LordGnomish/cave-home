// SPDX-License-Identifier: Apache-2.0
//! A simulated bridge: what it answers and whom it calls, as the documentation
//! of Nuki's Bridge HTTP API 1.13.3 describes it. Every name, number and value is
//! of a home of ours.

use crate::support::{TestError, TestResult, pace, within};
use cave_home_lock::home::{BridgeConfig, NukiConfig, Pace, Token};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpSocket, TcpStream};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

/// The access code of the bridge.
pub const TOKEN: &str = "for-the-tests-only";

/// The number of the front door, 2B00F1C4 in hexadecimal.
pub const FRONT: u64 = 721_482_180;
pub const OPENER: u64 = 805_306_369;

/// What the bridge does with a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Does {
    /// It is done, and the lock is in this state then.
    Its(u8),
    /// It is not done, and the lock is in this state then.
    Fails(u8),
    /// It takes the command and never answers.
    Hangs,
}

/// A lock behind the bridge.
#[derive(Debug, Clone)]
pub struct Behind {
    pub device_type: u8,
    pub name: &'static str,
    /// How it is.
    pub is: Value,
    /// Whether the bridge reaches it.
    pub is_reached: bool,
}

/// A question: what it is about, and its parameters without the signature.
pub type Question = (String, BTreeMap<String, String>);

pub struct State {
    pub locks: BTreeMap<u64, Behind>,
    /// What the bridge remembers of each lock.
    remembers: BTreeMap<u64, Value>,
    pub token: &'static str,
    /// How many questions it takes for ones that it has heard already.
    pub repeats: usize,
    /// The status of every answer, if it is not the right one.
    pub status: Option<u16>,
    /// How many questions about one lock it is too busy for.
    pub is_busy: usize,
    pub does: Does,
    /// How long it looks for a lock that it does not reach.
    pub searches: Duration,
    /// Whether `/info` says which locks it hears.
    pub tells_range: bool,
    /// Whether it writes strange signs into the list of its calls, as the
    /// firmware 2.18.0 does.
    pub garbles: bool,
    pub calls: Vec<(u64, String)>,
    /// What it answers instead, byte for byte, by what it is asked for.
    pub says: BTreeMap<&'static str, String>,
    asked: Vec<Question>,
    signatures: BTreeSet<String>,
    now: usize,
    /// How many questions it had at once.
    pub at_once: usize,
    stamp: u32,
}

/// A bridge that runs.
pub struct Bridge {
    pub address: SocketAddr,
    state: Arc<Mutex<State>>,
    news: Arc<Notify>,
    serving: JoinHandle<()>,
}

/// A bridge at whose door so many wait that nobody else gets in.
pub struct Full {
    listener: TcpListener,
    waiting: Vec<TcpStream>,
    state: Arc<Mutex<State>>,
}

/// Listen at `address` as soon as it is free, with room for so many in front of
/// the door.
async fn listen(address: SocketAddr, room: u32) -> Result<TcpListener, TestError> {
    within("the address of the bridge", async {
        loop {
            let socket = TcpSocket::new_v4()?;
            socket.set_reuseaddr(true)?;
            if socket.bind(address).is_ok() {
                if let Ok(listener) = socket.listen(room) {
                    return Ok(listener);
                }
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await?
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

/// The front door, locked, with its sensor.
pub fn front_door() -> Behind {
    Behind {
        device_type: 4,
        name: "Front door",
        is: json!({
            "mode": 2, "state": 1, "stateName": "locked", "batteryCritical": false,
            "batteryCharging": false, "batteryChargeState": 61, "keypadBatteryCritical": false,
            "doorsensorState": 2, "doorsensorStateName": "door closed",
        }),
        is_reached: true,
    }
}

pub fn opener() -> Behind {
    Behind {
        device_type: 2,
        name: "Street",
        is: json!({
            "mode": 2, "state": 1, "stateName": "online", "batteryCritical": false,
            "ringactionTimestamp": "2026-12-01T10:00:00+00:00", "ringactionState": false,
        }),
        is_reached: true,
    }
}

impl Bridge {
    pub async fn start(locks: &[(u64, Behind)]) -> Result<Self, TestError> {
        let mut state = State {
            remembers: BTreeMap::new(),
            locks: locks.iter().cloned().collect(),
            token: TOKEN,
            repeats: 0,
            status: None,
            is_busy: 0,
            does: Does::Its(1),
            searches: Duration::ZERO,
            tells_range: true,
            garbles: false,
            calls: Vec::new(),
            says: BTreeMap::new(),
            asked: Vec::new(),
            signatures: BTreeSet::new(),
            now: 0,
            at_once: 0,
            stamp: 0,
        };
        for (id, _) in locks {
            state.hears(*id);
        }
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        Self::serve(listener, Arc::new(Mutex::new(state)))
    }

    fn serve(listener: TcpListener, state: Arc<Mutex<State>>) -> Result<Self, TestError> {
        let address = listener.local_addr()?;
        let news = Arc::<Notify>::default();
        let (shared, teller) = (state.clone(), news.clone());
        let serving = tokio::spawn(async move {
            let mut connections = tokio::task::JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                connections.spawn(answer(stream, shared.clone(), teller.clone()));
            }
        });
        Ok(Self {
            address,
            state,
            news,
            serving,
        })
    }

    /// Lose its power, and with it every connection. Returns what is needed to
    /// have it back.
    pub async fn loses_power(mut self) -> (SocketAddr, Arc<Mutex<State>>) {
        self.serving.abort();
        // It ends because of the line before.
        let _ = (&mut self.serving).await;
        (self.address, self.state.clone())
    }

    /// The bridge that had lost its power is back, at the same address.
    pub async fn back(
        (address, state): (SocketAddr, Arc<Mutex<State>>),
    ) -> Result<Self, TestError> {
        Self::serve(listen(address, 1024).await?, state)
    }

    /// Take no connection from now on, neither well nor badly: whoever wants one
    /// waits for it.
    pub async fn takes_nobody(self) -> Result<Full, TestError> {
        let (address, state) = self.loses_power().await;
        let listener = listen(address, 1).await?;
        let mut waiting = Vec::new();
        let long = Duration::from_millis(300);
        while let Ok(stream) = tokio::time::timeout(long, TcpStream::connect(address)).await {
            waiting.push(stream?);
        }
        Ok(Full {
            listener,
            waiting,
            state,
        })
    }

    /// Take connections again.
    pub fn takes_everybody(full: Full) -> Result<Self, TestError> {
        drop(full.waiting);
        Self::serve(full.listener, full.state)
    }

    pub fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// How the home is told of this bridge.
    pub fn config(&self) -> NukiConfig {
        self.at(pace())
    }

    pub fn at(&self, pace: Pace) -> NukiConfig {
        NukiConfig {
            bridges: vec![BridgeConfig {
                host: self.address.ip().to_string(),
                port: self.address.port(),
                token: Token::new(TOKEN.to_owned()),
            }],
            pace,
            ..NukiConfig::default()
        }
    }

    /// Something happens at the lock `id`, and the bridge hears of it.
    pub fn happens(&self, id: u64, name: &str, value: impl Into<Value>) {
        let mut state = self.state();
        if let Some(lock) = state.locks.get_mut(&id) {
            lock.is[name] = value.into();
        }
        state.hears(id);
    }

    /// Somebody has rung at the Opener `id` at `time`. `flag`: what the bridge says
    /// about whether that was just now, if it says it.
    pub fn is_rung(&self, id: u64, time: &str, flag: Option<bool>) {
        if let Some(lock) = self.state().locks.get_mut(&id) {
            match (&mut lock.is, flag) {
                (Value::Object(is), None) => drop(is.remove("ringactionState")),
                (is, flag) => is["ringactionState"] = json!(flag),
            }
        }
        self.happens(id, "ringactionTimestamp", time);
    }

    /// Whether the bridge reaches the lock `id` from now on.
    pub fn reaches(&self, id: u64, is_reached: bool) {
        if let Some(lock) = self.state().locks.get_mut(&id) {
            lock.is_reached = is_reached;
        }
    }

    /// Forget what it has heard of its locks, as it can when it starts again.
    pub fn forgets(&self) {
        self.state().remembers.clear();
    }

    /// The questions about `what` until now.
    pub fn asked(&self, what: &str) -> Vec<BTreeMap<String, String>> {
        let asked = self.state().asked.clone();
        let asked = asked.into_iter().filter(|(about, _)| about == what);
        asked.map(|(_, with)| with).collect()
    }

    /// Wait until `is_so`. It is looked at after every question.
    pub async fn until(
        &self,
        what: &str,
        is_so: impl Fn(&Self) -> bool + Send + Sync,
    ) -> TestResult {
        within(what, async {
            while !is_so(self) {
                self.news.notified().await;
            }
        })
        .await
    }

    /// Wait until it was asked about `what` for `count` times more.
    pub async fn is_asked(&self, what: &str, count: usize) -> TestResult {
        let enough = self.asked(what).len() + count;
        self.until(what, |bridge| bridge.asked(what).len() >= enough)
            .await
    }

    /// Call everybody who wants to hear of changes, and say `body`.
    pub async fn calls(&self, body: &Value) -> Result<Vec<u16>, TestError> {
        let urls: Vec<String> = self
            .state()
            .calls
            .iter()
            .map(|(_, url)| url.clone())
            .collect();
        let mut answers = Vec::new();
        for url in urls {
            answers.push(within("a call", post(&url, body)).await??);
        }
        Ok(answers)
    }
}

/// Post `body` to `url`, and return the status of the answer.
pub async fn post(url: &str, body: &Value) -> Result<u16, TestError> {
    let rest = url.strip_prefix("http://").ok_or("no address")?;
    let (place, path) = rest.split_once('/').ok_or("no path")?;
    let mut stream = TcpStream::connect(place).await?;
    let body = body.to_string();
    let request = format!(
        "POST /{path} HTTP/1.1\r\nHost: {place}\r\nContent-Type: application/json\r\n\
         Content-Length: {}\r\n\r\n{body}",
        body.len()
    );
    stream.write_all(request.as_bytes()).await?;
    let mut answer = String::new();
    stream.read_to_string(&mut answer).await?;
    let status = answer.split(' ').nth(1).ok_or("no answer")?;
    Ok(status.parse()?)
}

impl State {
    /// The bridge hears how the lock `id` is.
    fn hears(&mut self, id: u64) {
        self.stamp += 1;
        let (hour, minute) = (self.stamp / 60, self.stamp % 60);
        if let Some(lock) = self.locks.get(&id) {
            let mut is = lock.is.clone();
            is["timestamp"] = json!(format!("2026-12-23T{hour:02}:{minute:02}:00+00:00"));
            self.remembers.insert(id, is);
        }
    }

    /// Somebody asks `about` something. Returns the status of the answer, the
    /// answer, and how long it takes.
    fn is_asked(
        &mut self,
        about: String,
        with: BTreeMap<String, String>,
    ) -> (u16, String, Duration) {
        self.now += 1;
        self.at_once = self.at_once.max(self.now);
        let mut with = with;
        let is_repeated = self.repeats > 0;
        self.repeats = self.repeats.saturating_sub(1);
        let is_signed = self.is_signed(&mut with) && !is_repeated;
        let (status, body) = match self.status {
            Some(status) => (status, Value::Null),
            None if !is_signed => (401, Value::Null),
            None => self.answer(&about, &with),
        };
        let mut body = body.to_string();
        if status == 200 {
            if let Some(says) = self.says.get(about.as_str()) {
                body.clone_from(says);
            } else if self.garbles && about == "callback/list" {
                body = body.replace("http:", "http\u{5}3A").replace('/', "%2F");
            }
        }
        let id = with.get("nukiId").and_then(|id| id.parse().ok());
        let lock = id.and_then(|id: u64| self.locks.get(&id));
        let is_missing = lock.is_some_and(|lock| !lock.is_reached);
        let takes = if is_missing {
            self.searches
        } else {
            Duration::ZERO
        };
        self.asked.push((about, with));
        (status, body, takes)
    }

    /// The status of the answer, and the answer.
    fn answer(&mut self, about: &str, with: &BTreeMap<String, String>) -> (u16, Value) {
        let id = with.get("nukiId").and_then(|id| id.parse().ok());
        let id: u64 = id.unwrap_or_default();
        match about {
            "list" => {
                let locks = self.locks.iter().map(|(id, lock)| {
                    json!({
                        "nukiId": id, "deviceType": lock.device_type, "name": lock.name,
                        "lastKnownState": self.remembers.get(id),
                    })
                });
                (200, locks.collect())
            }
            "info" => {
                let heard = self.locks.iter().filter(|(_, lock)| lock.is_reached);
                let heard = heard.map(|(id, lock)| {
                    json!({ "nukiId": id, "deviceType": lock.device_type, "paired": true })
                });
                let mut info = json!({ "bridgeType": 1, "uptime": 120 });
                if self.tells_range {
                    info["scanResults"] = heard.collect();
                }
                (200, info)
            }
            "lockState" | "lockAction" => {
                if self.is_busy > 0 {
                    self.is_busy -= 1;
                    return (503, Value::Null);
                }
                let Some(lock) = self.locks.get_mut(&id) else {
                    return (404, Value::Null);
                };
                if with.get("deviceType") != Some(&lock.device_type.to_string()) {
                    return (404, Value::Null);
                }
                if !lock.is_reached {
                    return (503, Value::Null);
                }
                let mut is_done = true;
                if about == "lockAction" {
                    let (Does::Its(state) | Does::Fails(state)) = self.does else {
                        return (0, Value::Null);
                    };
                    is_done = matches!(self.does, Does::Its(_));
                    lock.is["state"] = json!(state);
                }
                self.hears(id);
                let mut said = if about == "lockAction" {
                    json!({ "batteryCritical": false })
                } else {
                    self.locks[&id].is.clone()
                };
                said["success"] = json!(is_done);
                (200, said)
            }
            "callback/list" => {
                let calls = self.calls.iter();
                (
                    200,
                    json!({ "callbacks": calls.map(|(id, url)| json!({ "id": id, "url": url })).collect::<Value>() }),
                )
            }
            "callback/add" => {
                let has_room = self.calls.len() < 3;
                if let (true, Some(url)) = (has_room, with.get("url")) {
                    let id = (0..3).find(|id| self.calls.iter().all(|(used, _)| used != id));
                    self.calls.push((id.unwrap_or_default(), url.clone()));
                }
                (200, json!({ "success": has_room }))
            }
            "callback/remove" => {
                let id = with.get("id").and_then(|id| id.parse::<u64>().ok());
                self.calls.retain(|(known, _)| Some(*known) != id);
                (200, json!({ "success": true }))
            }
            _ => (404, Value::Null),
        }
    }

    /// Whether a question shows that somebody knows the access code, and was not
    /// asked before.
    fn is_signed(&mut self, with: &mut BTreeMap<String, String>) -> bool {
        let [Some(time), Some(number), Some(hash)] =
            ["ts", "rnr", "hash"].map(|name| with.remove(name))
        else {
            return false;
        };
        let expected = Sha256::digest(format!("{time},{number},{}", self.token));
        let expected = expected.iter().fold(String::new(), |mut text, byte| {
            let _ = write!(text, "{byte:02x}");
            text
        });
        expected == hash && self.signatures.insert(hash)
    }
}

async fn answer(mut stream: TcpStream, state: Arc<Mutex<State>>, news: Arc<Notify>) {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        match stream.read_u8().await {
            Ok(byte) => head.push(byte),
            Err(_) => return,
        }
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let target = head.split(' ').nth(1).unwrap_or_default().to_owned();
    let (about, with) = target.split_once('?').unwrap_or((&target, ""));
    let about = about.trim_start_matches('/').to_owned();
    let with: BTreeMap<String, String> = with
        .split('&')
        .filter_map(|pair| pair.split_once('='))
        .map(|(name, value)| (name.to_owned(), decoded(value)))
        .collect();
    let (status, body, takes) = state
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .is_asked(about, with);
    news.notify_one();
    let is_done = || state.lock().unwrap_or_else(PoisonError::into_inner).now -= 1;
    if status == 0 {
        // It never answers. The other side gives up some time.
        let _ = stream.read_u8().await;
        return is_done();
    }
    // Whoever asks twice at once would be seen now.
    tokio::time::sleep(Duration::from_millis(1) + takes).await;
    let answer = format!(
        "HTTP/1.1 {status} Answer\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\
         Connection: close\r\n\r\n{body}",
        body.len()
    );
    is_done();
    let _ = stream.write_all(answer.as_bytes()).await;
}

/// A value of a question, with what `%` and two digits stand for.
fn decoded(value: &str) -> String {
    let mut bytes = Vec::new();
    let mut rest = value.as_bytes();
    while let [first, behind @ ..] = rest {
        let sign = behind.get(..2).filter(|_| *first == b'%');
        let sign = sign.and_then(|sign| std::str::from_utf8(sign).ok());
        if let Some(sign) = sign.and_then(|sign| u8::from_str_radix(sign, 16).ok()) {
            bytes.push(sign);
            rest = behind.get(2..).unwrap_or_default();
        } else {
            bytes.push(*first);
            rest = behind;
        }
    }
    String::from_utf8_lossy(&bytes).into_owned()
}
