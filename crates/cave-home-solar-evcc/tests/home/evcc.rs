// SPDX-License-Identifier: Apache-2.0
//! A small evcc, written from the description of its interface: it answers to
//! `/api/state`, tells of changes at `/ws`, and takes orders for its charge
//! points.

use cave_home_energy::testing::{Device, Reply, TestError, TestHome, TestResult, quick, within};
use cave_home_energy::{Address, Pace};
use cave_home_solar_evcc::home::{Evcc, EvccConfig, PORT};
use futures::future::BoxFuture;
use futures::{SinkExt, StreamExt};
use parking_lot::Mutex;
use serde_json::{Map, Value, json};
use std::sync::Arc;
use std::time::Duration;
use time::macros::datetime;
use tokio::net::TcpStream;
use tokio::sync::{broadcast, watch};
use tokio_tungstenite::WebSocketStream;
use tokio_tungstenite::tungstenite::Message;
use tokio_tungstenite::tungstenite::protocol::frame::Frame;
use tokio_tungstenite::tungstenite::protocol::frame::coding::{Data, OpCode};

/// The most it says in one part.
const PART: usize = 1024 * 1024;

/// What it does with a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lines {
    /// It tells of everything there.
    Open,
    /// It does so after a moment.
    Late,
    /// It has none.
    None,
    /// It takes them and says nothing there.
    Mute,
    /// The computer it runs on has stood still: nobody gets an answer.
    Dead,
}

struct Model {
    state: Value,
    lines: Lines,
    /// What it says to an order instead of doing it.
    refuses: Option<u16>,
    /// So often it has an error instead of its state.
    errors: usize,
}

struct Shared {
    model: Mutex<Model>,
    news: broadcast::Sender<String>,
    hang_up: watch::Sender<()>,
    /// How many lines there have been.
    opened: watch::Sender<usize>,
}

pub struct SmallEvcc {
    pub device: Device,
    shared: Arc<Shared>,
}

/// A house at noon: a roof, a battery that is charged, and a car that is.
pub fn noon() -> Value {
    json!({
        "siteTitle": "Home",
        "version": "0.321.1",
        "forecast": { "solar": { "scale": 1.0 } },
        "grid": { "power": -320.4, "energy": 1200.5, "returnEnergy": 3400.25 },
        "pvPower": 6100,
        "pvEnergy": 9000.5,
        "homePower": 480,
        "battery": {
            "power": -1500, "soc": 71, "capacity": 10, "energy": 400, "returnEnergy": 450.5
        },
        "loadpoints": [
            {
                "title": "Garage",
                "alwaysCharge": "off",
                "chargePower": 3800,
                "charging": true,
                "connected": true,
                "sessionEnergy": 5400,
                "chargeTotalImport": 2100.75,
                "limitSoc": 80,
                "minCurrent": 6,
                "maxCurrent": 16,
                "mode": "smart",
                "vehicleSoc": 54,
                "vehicleTitle": "Blue car"
            },
            {
                "title": "Carport",
                "alwaysCharge": "off",
                "chargePower": 0,
                "charging": false,
                "connected": false,
                "sessionEnergy": 0,
                "limitSoc": 0,
                "minCurrent": 6,
                "maxCurrent": 32,
                "mode": "off",
                "vehicleSoc": 0,
                "vehicleTitle": ""
            }
        ]
    })
}

/// The state as the WebSocket has it: one key for each value.
fn paths(state: &Value) -> Value {
    let mut paths = Map::new();
    for (key, value) in state.as_object().into_iter().flatten() {
        if let (true, Some(points)) = (key == "loadpoints", value.as_array()) {
            for (place, point) in points.iter().enumerate() {
                for (key, value) in point.as_object().into_iter().flatten() {
                    paths.insert(format!("loadpoints.{place}.{key}"), value.clone());
                }
            }
        } else {
            paths.insert(key.clone(), value.clone());
        }
    }
    Value::Object(paths)
}

impl SmallEvcc {
    pub async fn start(state: Value, lines: Lines) -> Result<Self, TestError> {
        let shared = Arc::new(Shared {
            model: Mutex::new(Model {
                state,
                lines,
                refuses: None,
                errors: 0,
            }),
            news: broadcast::channel(256).0,
            hang_up: watch::channel(()).0,
            opened: watch::channel(0).0,
        });
        let (answers, line) = (shared.clone(), shared.clone());
        let device = Device::with_line(
            move |asked| answers.answer(&asked.what),
            move |stream| -> BoxFuture<'static, ()> {
                let shared = line.clone();
                Box::pin(async move {
                    shared.serve(stream).await;
                })
            },
        )
        .await?;
        Ok(Self { device, shared })
    }

    /// Something changes, and all lines hear of it.
    pub fn change(&self, path: &str, value: &Value) {
        self.shared.change(path, value);
    }

    /// Say this on all lines.
    pub fn say(&self, text: &str) {
        let _ = self.shared.news.send(text.to_owned());
    }

    /// Have another state, and tell nobody.
    pub fn becomes(&self, state: Value) {
        self.shared.model.lock().state = state;
    }

    pub fn lines(&self, lines: Lines) {
        self.shared.model.lock().lines = lines;
    }

    pub fn refuses(&self, status: Option<u16>) {
        self.shared.model.lock().refuses = status;
    }

    /// Have an error the next time somebody asks for the state.
    pub fn has_an_error(&self) {
        self.shared.model.lock().errors = 1;
    }

    /// Close every line.
    pub fn hang_up(&self) {
        self.shared.hang_up.send_replace(());
    }

    /// Wait until there have been `count` lines.
    pub async fn line(&self, count: usize) -> TestResult {
        let mut opened = self.shared.opened.subscribe();
        within("a line", opened.wait_for(|opened| *opened >= count))
            .await?
            .map(|_| ())?;
        Ok(())
    }

    /// The orders it was given.
    pub fn orders(&self) -> Vec<String> {
        let orders = self.device.orders().into_iter();
        orders.map(|asked| asked.what).collect()
    }
}

/// Put `value` where the `steps` lead from `place` on.
fn put<'a>(mut place: &mut Value, steps: impl Iterator<Item = &'a str>, value: &Value) {
    for step in steps {
        place = match step.parse::<usize>() {
            Ok(number) => &mut place[number],
            Err(_) => &mut place[step],
        };
    }
    *place = value.clone();
}

impl Shared {
    fn change(&self, path: &str, value: &Value) {
        let mut steps = path.split('.');
        let first = steps.next().unwrap_or_default();
        put(&mut self.model.lock().state[first], steps, value);
        let _ = self.news.send(json!({ path: value }).to_string());
    }

    fn answer(&self, what: &str) -> Reply {
        if self.model.lock().lines == Lines::Dead {
            return Reply::Silence;
        }
        if what == "GET /api/state" {
            let mut model = self.model.lock();
            if model.errors > 0 {
                model.errors -= 1;
                return Reply::With(500, String::new());
            }
            drop(model);
            return Reply::With(200, self.model.lock().state.to_string());
        }
        let refuses = self.model.lock().refuses;
        if let Some(status) = refuses {
            return Reply::With(status, json!({ "error": "no" }).to_string());
        }
        let done = || {
            let path = what.strip_prefix("POST /api/loadpoints/")?;
            let mut steps = path.split('/');
            let place = steps.next()?.parse::<usize>().ok()?.checked_sub(1)?;
            let key = match steps.next()? {
                "mode" => "mode",
                "alwayscharge" => "alwaysCharge",
                "limitsoc" => "limitSoc",
                "mincurrent" => "minCurrent",
                "maxcurrent" => "maxCurrent",
                _ => return None,
            };
            let value = steps.next()?;
            let value = value
                .parse::<f64>()
                .map_or_else(|_| json!(value), |value| json!(value));
            self.change(&format!("loadpoints.{place}.{key}"), &value);
            Some(value)
        };
        done().map_or_else(
            || Reply::With(404, String::new()),
            |value| Reply::With(200, json!({ "result": value }).to_string()),
        )
    }

    async fn serve(&self, stream: TcpStream) -> Option<()> {
        let lines = self.model.lock().lines;
        if lines == Lines::None {
            return None;
        }
        let mut hang_up = self.hang_up.subscribe();
        let mut news = self.news.subscribe();
        let mut line = tokio_tungstenite::accept_async(stream).await.ok()?;
        self.opened.send_modify(|opened| *opened += 1);
        if matches!(lines, Lines::Mute | Lines::Dead) {
            // Not even an answer to a ping.
            return std::future::pending().await;
        }
        if lines == Lines::Late {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let welcome = paths(&self.model.lock().state).to_string();
        line.send(Message::Text(welcome.into())).await.ok()?;
        loop {
            tokio::select! {
                _ = hang_up.changed() => return None,
                text = news.recv() => say(&mut line, text.ok()?).await?,
                message = line.next() => {
                    message?.ok()?;
                    // The answer to a ping goes out with the next message.
                    line.flush().await.ok()?;
                }
            }
        }
    }
}

/// Say `text`, in parts if it is a long one.
async fn say(line: &mut WebSocketStream<TcpStream>, text: String) -> Option<()> {
    if text.len() < PART {
        return line.send(Message::Text(text.into())).await.ok();
    }
    let parts = text.as_bytes().chunks(PART);
    let last = parts.len() - 1;
    for (count, part) in parts.enumerate() {
        let kind = if count == 0 {
            Data::Text
        } else {
            Data::Continue
        };
        let frame = Frame::message(part.to_vec(), OpCode::Data(kind), count == last);
        line.send(Message::Frame(frame)).await.ok()?;
    }
    Some(())
}

pub fn home() -> Result<TestHome, TestError> {
    TestHome::at(datetime!(2021-06-21 13:00 +2), "Europe/Berlin")
}

pub fn listen(home: &TestHome, evcc: &SmallEvcc) -> Result<Evcc, TestError> {
    at_pace(home, evcc, quick())
}

pub fn at_pace(home: &TestHome, evcc: &SmallEvcc, pace: Pace) -> Result<Evcc, TestError> {
    let address = Address::read(&evcc.device.address.to_string(), PORT)?;
    let config = EvccConfig {
        pace,
        ..EvccConfig::at(address)
    };
    Ok(Evcc::start(config, &home.home)?)
}

/// Long enough for whatever would happen.
pub async fn a_while() {
    tokio::time::sleep(Duration::from_millis(250)).await;
}
