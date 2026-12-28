// SPDX-License-Identifier: Apache-2.0
//! A controller written for these tests. It speaks HTTP on 127.0.0.1 and says
//! what the documentation of the `OpenSprinkler` API says a controller says, with
//! a garden of our own.

use crate::support::TestError;
use cave_home_water::opensprinkler::Address;
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::task::JoinHandle;

/// The password of the garden, and its MD5 in small letters (`printf | md5sum`).
pub const PASSWORD: &str = "rain in may";
pub const HASH: &str = "d5021314807b2bad04b40da131d23856";

/// The time of the controller when a test begins.
pub const NOW: i64 = 1_797_000_000;

/// How it answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    Good,
    /// It takes the question and says nothing.
    Mute,
    /// What it says is no JSON.
    Broken,
    /// It begins and does not come to an end.
    HalfWay,
    /// It says more than anybody wants to hear.
    Endless,
    /// It hangs up at once.
    Gone,
    /// It does what it is told, and the answer to that gets lost.
    Forgetful,
    /// The same, once.
    ForgetfulOnce,
}

/// What is in it.
pub struct Garden {
    pub mood: Mood,
    pub password: Option<&'static str>,
    pub options: Value,
    pub stations: Value,
    pub programs: Vec<Value>,
    pub settings: Value,
    pub log: Value,
    /// What it says to a stop for a station that neither runs nor waits.
    pub refuses_with: i64,
    /// Stations that open others with them, all from 0 on.
    pub bundles: BTreeMap<usize, Vec<usize>>,
    /// A station that was stopped is in the queue for a moment longer.
    pub is_slow: bool,
    /// The next answer to this question gets lost.
    pub loses: Option<&'static str>,
    /// Every question but its password, in the order in which they came.
    pub asked: Vec<String>,
}

impl Garden {
    /// Firmware 2.2.1(4) with one board: a pump at station 8, two programmes, a
    /// rain sensor and nothing that runs.
    fn new() -> Self {
        Self {
            mood: Mood::Good,
            password: Some(HASH),
            options: json!({
                "fwv": 221, "fwm": 4, "hwv": 34, "ext": 0, "mas": 8, "mas2": 0,
                "sn1t": 1, "sn1o": 1, "sn2t": 0, "sn2o": 1, "wl": 80, "fpr0": 100, "fpr1": 0,
            }),
            stations: json!({
                "snames": ["Lawn", "Beds", "Hedge", "S04", "S05", "S06", "S07", "Pump"],
                "masop": [255], "masop2": [0], "stn_dis": [0b0111_1000],
                "stn_grp": [0, 0, 0, 0, 0, 0, 0, 255], "maxlen": 32,
            }),
            programs: vec![
                json!([
                    3,
                    127,
                    0,
                    [360, 0, 0, 0],
                    [600, 300, 0, 0, 0, 0, 0, 0],
                    "Morning",
                    [0, 33, 415]
                ]),
                json!([
                    64,
                    21,
                    0,
                    [1200, -1, -1, -1],
                    [0, 0, 900, 0, 0, 0, 0, 0],
                    "Hedge only",
                    [0, 33, 415]
                ]),
            ],
            settings: json!({
                "devt": NOW, "nbrd": 1, "en": 1, "sn1": 0, "sn2": 0, "rd": 0, "rdst": 0,
                "mac": "00:00:5E:00:53:01", "sbits": [0, 0], "ps": idle(8), "lrun": [0, 0, 0, 0],
                "pq": 0, "pt": 0, "nq": 0, "flwrt": 30, "flcrt": 0, "dname": "Garden",
            }),
            log: json!([]),
            refuses_with: 17,
            bundles: BTreeMap::new(),
            is_slow: false,
            loses: None,
            asked: Vec::new(),
        }
    }

    /// Station `sid`, from 0 on, runs for `pid` and has `rem` seconds left.
    pub fn runs(&mut self, sid: usize, pid: i64, rem: i64) {
        self.queued(sid, pid, rem, self.devt());
        let byte = self.settings["sbits"][sid / 8].as_i64().unwrap_or_default();
        self.settings["sbits"][sid / 8] = json!(byte | 1 << (sid % 8));
    }

    /// It waits for its turn at `start`.
    pub fn queued(&mut self, sid: usize, pid: i64, rem: i64, start: i64) {
        self.settings["ps"][sid] = json!([pid, rem, start, 0]);
    }

    /// It runs and waits no more.
    pub fn rests(&mut self, sid: usize) {
        self.settings["ps"][sid] = json!([0, 0, 0, 0]);
        let byte = self.settings["sbits"][sid / 8].as_i64().unwrap_or_default();
        self.settings["sbits"][sid / 8] = json!(byte & !(1 << (sid % 8)));
    }

    /// The station `leader` opens `members` with it, and runs.
    pub fn leads(&mut self, leader: usize, members: &[usize]) {
        self.bundles.insert(leader, members.to_vec());
        self.stations["stn_bnd"] = json!([1 << leader]);
        self.runs(leader, 99, 600);
        self.shows_bundles();
    }

    /// Have the bits show what the leaders that run hold open.
    fn shows_bundles(&mut self) {
        let before = self.settings["bap"][0].as_i64().unwrap_or_default();
        let now = self.devt();
        let runs = |sid: &usize| {
            let run = &self.settings["ps"][*sid];
            run[0] != json!(0) && run[2].as_i64().is_some_and(|begins| begins <= now)
        };
        let held = self.bundles.iter().filter(|(leader, _)| runs(leader));
        let held = held.flat_map(|(_, members)| members);
        let held = held.fold(0, |held, member| held | 1_i64 << member);
        let direct = (0..8).filter(runs).fold(0, |bits, sid| bits | 1_i64 << sid);
        let open = self.settings["sbits"][0].as_i64().unwrap_or_default();
        self.settings["bap"] = json!([held]);
        self.settings["sbits"][0] = json!(open & !(before & !direct) | held);
    }

    /// `seconds` go by in the garden.
    pub fn later(&mut self, seconds: i64) {
        let now = self.devt() + seconds;
        self.settings["devt"] = json!(now);
        for sid in 0..self.count() {
            let [pid, rem] = [0, 1].map(|at| self.settings["ps"][sid][at].as_i64().unwrap_or(0));
            if pid != 0 && self.is_open(sid) {
                self.settings["ps"][sid][1] = json!(rem - seconds);
                if rem <= seconds {
                    self.rests(sid);
                    self.settings["lrun"] = json!([sid, pid, rem, now - seconds + rem]);
                }
            }
        }
    }

    fn devt(&self) -> i64 {
        self.settings["devt"].as_i64().unwrap_or_default()
    }

    fn count(&self) -> usize {
        self.stations["snames"].as_array().map_or(0, Vec::len)
    }

    pub fn is_open(&self, sid: usize) -> bool {
        let byte = self.settings["sbits"][sid / 8].as_i64().unwrap_or_default();
        byte & (1 << (sid % 8)) != 0
    }

    fn answer(&mut self, path: &str, fields: &BTreeMap<String, String>) -> Value {
        if self.password.is_some() && fields.get("pw").map(String::as_str) != self.password {
            return json!({ "result": 2 });
        }
        let number = |name: &str| fields.get(name).and_then(|text| text.parse::<i64>().ok());
        let index = |name: &str| number(name).and_then(|number| usize::try_from(number).ok());
        match path {
            "/jc" => self.settings.clone(),
            "/jo" => self.options.clone(),
            "/jn" => self.stations.clone(),
            "/jp" => json!({
                "nprogs": self.programs.len(), "nboards": 1, "mnp": 40, "pd": self.programs,
            }),
            "/jl" => self.log.clone(),
            "/je" => {
                let bundles = self.bundles.iter().map(|(leader, members)| {
                    let bits = members.iter().fold(0, |bits, member| bits | 1 << member);
                    let station = json!({ "st": 7, "sd": format!("{bits:02X}") });
                    (leader.to_string(), station)
                });
                Value::Object(bundles.collect())
            }
            "/cm" => self.station(index("sid"), number("en"), number("t")),
            "/cv" => {
                if fields.contains_key("rsn") {
                    (0..self.count()).for_each(|sid| self.rests(sid));
                }
                if let Some(is_on) = number("en") {
                    self.settings["en"] = json!(is_on);
                }
                if let Some(hours) = number("rd") {
                    let until = if hours == 0 {
                        0
                    } else {
                        self.devt() + hours * 3600
                    };
                    self.settings["rd"] = json!(i64::from(hours != 0));
                    self.settings["rdst"] = json!(until);
                }
                json!({ "result": 1 })
            }
            "/pq" => {
                let seconds = number("repl").unwrap_or_default();
                self.settings["pq"] = json!(i64::from(seconds != 0));
                self.settings["pt"] = json!(seconds);
                json!({ "result": 1 })
            }
            "/mp" | "/cp" => {
                let program = index("pid").and_then(|pid| self.programs.get_mut(pid));
                let Some(program) = program else {
                    return json!({ "result": 17 });
                };
                if let Some(is_on) = number("en") {
                    let flag = program[0].as_i64().unwrap_or_default();
                    program[0] = json!(flag & !1 | is_on);
                }
                json!({ "result": 1 })
            }
            _ => json!({ "result": 32 }),
        }
    }

    /// `/cm`: a pump is not opened by itself, and nothing that runs is opened.
    fn station(&mut self, sid: Option<usize>, en: Option<i64>, time: Option<i64>) -> Value {
        let Some(sid) = sid.filter(|sid| *sid < self.count()) else {
            return json!({ "result": 17 });
        };
        let is_there = self.settings["ps"][sid][0] != json!(0);
        if en == Some(0) {
            // Nothing is stopped that neither runs nor waits.
            if !is_there {
                return json!({ "result": self.refuses_with });
            }
            let run = self.settings["ps"][sid].clone();
            self.rests(sid);
            self.shows_bundles();
            if self.is_slow {
                self.settings["ps"][sid] = run;
            }
            return json!({ "result": 1 });
        }
        if is_there && !self.is_open(sid) && self.is_slow {
            self.rests(sid);
            return json!({ "result": 48 });
        }
        if is_there || self.options["mas"] == json!(sid + 1) {
            return json!({ "result": 48 });
        }
        match time {
            Some(time @ 1..=64_800) => self.runs(sid, 99, time),
            Some(_) => return json!({ "result": 17 }),
            None => return json!({ "result": 16 }),
        }
        json!({ "result": 1 })
    }
}

/// Nothing in the queue for `count` stations.
pub fn idle(count: usize) -> Value {
    json!(vec![[0, 0, 0, 0]; count])
}

/// The controller while it has power.
pub struct Controller {
    pub garden: Arc<Mutex<Garden>>,
    port: u16,
    /// How many questions it had at the same time at most.
    pub at_once: Arc<AtomicUsize>,
    power: Option<JoinHandle<()>>,
}

impl Controller {
    pub async fn new() -> Result<Self, TestError> {
        Self::with(|_| {}).await
    }

    /// One with something else in it.
    pub async fn with(change: impl FnOnce(&mut Garden)) -> Result<Self, TestError> {
        let mut garden = Garden::new();
        change(&mut garden);
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let port = listener.local_addr()?.port();
        let mut controller = Self {
            garden: Arc::new(Mutex::new(garden)),
            port,
            at_once: Arc::default(),
            power: None,
        };
        controller.serve(listener);
        Ok(controller)
    }

    fn serve(&mut self, listener: TcpListener) {
        let (garden, most) = (self.garden.clone(), self.at_once.clone());
        let now = Arc::new(AtomicUsize::new(0));
        self.power = Some(tokio::spawn(async move {
            let mut calls = tokio::task::JoinSet::new();
            while let Ok((stream, _)) = listener.accept().await {
                let (garden, most, now) = (garden.clone(), most.clone(), now.clone());
                calls.spawn(async move {
                    most.fetch_max(now.fetch_add(1, Ordering::SeqCst) + 1, Ordering::SeqCst);
                    let _ = talk(stream, &garden, &now).await;
                });
            }
        }));
    }

    /// It loses its power: nobody listens there any more.
    pub async fn unplug(&mut self) {
        if let Some(power) = self.power.take() {
            power.abort();
            // It says that it was aborted, which is no news.
            let _ = power.await;
        }
    }

    /// It has power again, at the same address.
    pub async fn plug_in(&mut self) -> Result<(), TestError> {
        self.serve(TcpListener::bind(("127.0.0.1", self.port)).await?);
        Ok(())
    }

    pub fn address(&self) -> Result<Address, TestError> {
        Ok(Address::new("127.0.0.1", self.port)?)
    }

    /// Everything it was asked that has `text` in it.
    pub fn asked(&self, text: &str) -> Vec<String> {
        let mut asked = self.garden.lock().asked.clone();
        asked.retain(|asked| asked.contains(text));
        asked
    }

    pub fn change(&self, change: impl FnOnce(&mut Garden)) {
        change(&mut self.garden.lock());
    }
}

impl Drop for Controller {
    fn drop(&mut self) {
        if let Some(power) = &self.power {
            power.abort();
        }
    }
}

async fn talk(
    mut stream: TcpStream,
    garden: &Mutex<Garden>,
    now: &AtomicUsize,
) -> std::io::Result<()> {
    let mut head = Vec::new();
    while !head.ends_with(b"\r\n\r\n") {
        let byte = stream.read_u8().await?;
        head.push(byte);
    }
    let head = String::from_utf8_lossy(&head).into_owned();
    let target = head.split(' ').nth(1).unwrap_or_default();
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let fields = query.split('&').filter_map(|field| field.split_once('='));
    let fields: BTreeMap<String, String> = fields
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
    let (mood, answer) = {
        let mut garden = garden.lock();
        let shown = query.split('&').filter(|field| !field.starts_with("pw="));
        let shown = shown.collect::<Vec<_>>().join("&");
        garden.asked.push(format!("{path}?{shown}"));
        let mood = garden.mood;
        // One that says nothing useful does nothing either.
        let answer = match mood {
            Mood::Good | Mood::Forgetful | Mood::ForgetfulOnce => garden.answer(path, &fields),
            _ => Value::Null,
        };
        if mood == Mood::ForgetfulOnce && !path.starts_with("/j") {
            garden.mood = Mood::Good;
        }
        let is_lost = garden.loses.take_if(|lost| *lost == path).is_some();
        drop(garden);
        (if is_lost { Mood::Gone } else { mood }, answer)
    };
    let is_order = !path.starts_with("/j");
    let start = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n";
    // It takes the next question when this one is answered.
    now.fetch_sub(1, Ordering::SeqCst);
    match mood {
        Mood::Forgetful | Mood::ForgetfulOnce if is_order => {}
        Mood::Good | Mood::Forgetful | Mood::ForgetfulOnce => {
            stream
                .write_all(format!("{start}{answer}").as_bytes())
                .await?;
        }
        Mood::Mute => tokio::time::sleep(Duration::from_secs(600)).await,
        Mood::Broken => {
            stream
                .write_all(format!("{start}<html>welcome</html>").as_bytes())
                .await?;
        }
        Mood::HalfWay => {
            stream
                .write_all(format!("{start}{{\"devt\":17970").as_bytes())
                .await?;
        }
        Mood::Endless => {
            stream
                .write_all(format!("{start}{{\"a\":\"").as_bytes())
                .await?;
            loop {
                stream.write_all(&[b'a'; 4096]).await?;
            }
        }
        Mood::Gone => {}
    }
    stream.shutdown().await
}
