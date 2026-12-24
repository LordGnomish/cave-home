// SPDX-License-Identifier: Apache-2.0
//! A small Somfy box for the tests: HTTPS on 127.0.0.1 with a certificate of
//! its own, devices, orders, and the news about both.

use crate::support::TestError;
use crate::wire::{Question, answer, next};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::task::{JoinHandle, JoinSet};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;
use tokio_rustls::rustls::pki_types::PrivateKeyDer;

pub const TOKEN: &str = "0123example4567";

/// What a motor does with an order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Obeys {
    /// It is where it shall be at once.
    #[default]
    AtOnce,
    /// It starts, and the test says how it ends.
    Starts,
    /// It does not start, for this reason.
    Refuses(&'static str),
    /// Nobody hears anything of it.
    Nothing,
}

/// How the box behaves.
#[derive(Debug, Clone, Default)]
pub struct Manners {
    /// It does not take the token.
    pub forgets_token: bool,
    pub obeys: Obeys,
    /// So many of the next orders it is too busy for.
    pub busy_orders: u32,
    /// It is so for all news.
    pub busy_news: bool,
    /// It answers whatever begins like this path with this status and text.
    pub says: Option<(&'static str, u16, String)>,
    /// It takes so long for whatever begins like this path.
    pub slow: Option<(&'static str, Duration)>,
    /// It takes so long for an order for a motor whose number begins like this.
    pub slow_motors: Option<(&'static str, Duration)>,
}

/// An order it has taken: the device, the command and its parameters.
pub type Order = (String, String, Value);

#[derive(Default)]
struct Inside {
    manners: Manners,
    devices: Vec<Value>,
    /// What each listener has not heard yet.
    listeners: BTreeMap<String, Vec<Value>>,
    orders: Vec<Order>,
    /// The paths it was asked for, with the token if there was one.
    asked: Vec<(String, Option<String>)>,
    count: u32,
    /// How many orders it takes its time for.
    slowed: usize,
}

pub struct Tahoma {
    pub address: SocketAddr,
    inside: Arc<Mutex<Inside>>,
    server: JoinHandle<()>,
    certificate: ServerConfig,
}

impl Drop for Tahoma {
    fn drop(&mut self) {
        self.server.abort();
    }
}

fn certificate() -> Result<ServerConfig, TestError> {
    let made = rcgen::generate_simple_self_signed(vec!["gateway.example".to_owned()])?;
    let key = PrivateKeyDer::try_from(made.signing_key.serialize_der())?;
    let provider = cave_home_freeathome::tls::provider();
    let config = ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()?
        .with_no_client_auth()
        .with_single_cert(vec![made.cert.der().clone()], key)?;
    Ok(config)
}

impl Tahoma {
    pub async fn start(devices: Vec<Value>) -> Result<Self, TestError> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let inside = Arc::new(Mutex::new(Inside {
            devices,
            ..Inside::default()
        }));
        let certificate = certificate()?;
        let server = serve(listener, certificate.clone(), inside.clone());
        Ok(Self {
            address,
            inside,
            server,
            certificate,
        })
    }

    pub fn behave(&self, change: impl FnOnce(&mut Manners)) {
        change(&mut self.inside.lock().manners);
    }

    /// It loses power. Nobody listens any more when it is back.
    pub async fn goes_away(&mut self) {
        self.server.abort();
        let _ = (&mut self.server).await;
        self.inside.lock().listeners.clear();
    }

    pub async fn comes_back(&mut self) -> Result<(), TestError> {
        // The port is free as soon as the last connection is gone.
        let listener = loop {
            match TcpListener::bind(self.address).await {
                Ok(listener) => break listener,
                Err(_) => tokio::time::sleep(Duration::from_millis(5)).await,
            }
        };
        self.server = serve(listener, self.certificate.clone(), self.inside.clone());
        Ok(())
    }

    /// Another box has its address now.
    pub async fn is_replaced(&mut self) -> Result<(), TestError> {
        self.goes_away().await;
        self.certificate = certificate()?;
        self.comes_back().await
    }

    /// It forgets who listens, and is there all the time.
    pub fn forgets_listeners(&self) {
        self.inside.lock().listeners.clear();
    }

    pub fn slowed(&self) -> usize {
        self.inside.lock().slowed
    }

    pub fn listeners(&self) -> usize {
        self.inside.lock().listeners.len()
    }

    pub fn orders(&self) -> Vec<Order> {
        self.inside.lock().orders.clone()
    }

    /// The names of the commands it has taken.
    pub fn commands(&self) -> Vec<String> {
        self.orders().into_iter().map(|order| order.1).collect()
    }

    /// Whatever it was asked with a token.
    pub fn signed(&self) -> usize {
        let asked = self.inside.lock().asked.clone();
        asked.iter().filter(|(_, token)| token.is_some()).count()
    }

    /// How often it was asked for a path that begins like this.
    pub fn asked(&self, path: &str) -> usize {
        let asked = self.inside.lock().asked.clone();
        asked
            .iter()
            .filter(|(one, _)| one.starts_with(path))
            .count()
    }

    /// The device `url` says how it is.
    pub fn says(&self, url: &str, state: &str, value: impl Into<Value>) {
        self.inside.lock().says(url, state, &value.into());
    }

    /// Something has happened.
    pub fn happens(&self, event: &Value) {
        self.inside.lock().happens(event);
    }

    /// Its devices are others now, without a word about it.
    pub fn has(&self, devices: Vec<Value>) {
        self.inside.lock().devices = devices;
    }

    /// The last order ends well, with everything that follows from it.
    pub fn arrives(&self) {
        let mut inside = self.inside.lock();
        let number = inside.count;
        inside.arrives(number);
    }

    /// The last order ends in the middle, for this reason.
    pub fn fails(&self, why: &str) {
        let mut inside = self.inside.lock();
        let number = inside.count;
        inside.goes_on(number, "FAILED", why);
    }
}

impl Inside {
    fn happens(&mut self, event: &Value) {
        for news in self.listeners.values_mut() {
            news.push(event.clone());
        }
    }

    fn says(&mut self, url: &str, state: &str, value: &Value) {
        let kind = if value.is_string() { 3 } else { 1 };
        let said = json!({ "name": state, "type": kind, "value": value });
        for device in &mut self.devices {
            if device["deviceURL"] == url {
                if let Some(states) = device["states"].as_array_mut() {
                    states.retain(|one| one["name"] != state);
                    states.push(said.clone());
                }
            }
        }
        self.happens(&json!({
            "name": "DeviceStateChangedEvent", "deviceURL": url, "deviceStates": [said],
        }));
    }

    fn goes_on(&mut self, number: u32, state: &str, why: &str) {
        let mut event = json!({
            "name": "ExecutionStateChangedEvent",
            "execId": format!("exec-{number}"),
            "newState": state,
        });
        if !why.is_empty() {
            event["failureTypeCode"] = json!(12);
            event["failureType"] = json!("ERROR_WHILE_EXECUTING");
            event["failedCommands"] = json!([{ "failureType": why }]);
        }
        self.happens(&event);
    }

    /// The motor of the order `number` is where it shall be.
    fn arrives(&mut self, number: u32) {
        let place = usize::try_from(number).unwrap_or_default();
        let order = self.orders.get(place.wrapping_sub(1)).cloned();
        if let Some((url, command, parameters)) = order {
            let states: Vec<(&str, Value)> = match command.as_str() {
                "deploy" => vec![
                    ("core:DeploymentState", json!(100)),
                    ("core:OpenClosedState", json!("open")),
                ],
                "undeploy" => vec![
                    ("core:DeploymentState", json!(0)),
                    ("core:OpenClosedState", json!("closed")),
                ],
                "open" => vec![
                    ("core:ClosureState", json!(0)),
                    ("core:OpenClosedState", json!("open")),
                ],
                "close" => vec![
                    ("core:ClosureState", json!(100)),
                    ("core:OpenClosedState", json!("closed")),
                ],
                "setClosure" => vec![("core:ClosureState", parameters[0].clone())],
                "setOrientation" => vec![("core:SlateOrientationState", parameters[0].clone())],
                _ => Vec::new(),
            };
            // One with RTS says nothing.
            for (state, value) in states.iter().filter(|_| !url.starts_with("rts:")) {
                self.says(&url, state, value);
            }
        }
        self.goes_on(number, "COMPLETED", "");
    }

    fn answer(&mut self, question: &Question) -> (u16, Value) {
        let path = question
            .path
            .strip_prefix("/enduser-mobile-web/1/enduserAPI/");
        let path = path.unwrap_or(&question.path).to_owned();
        let token = question.header("authorization").map(str::to_owned);
        self.asked.push((path.clone(), token.clone()));
        if let Some((begin, status, text)) = &self.manners.says {
            if path.starts_with(begin) {
                return (*status, Value::String(text.clone()));
            }
        }
        if path == "apiVersion" {
            return (200, json!({ "protocolVersion": "2026.1.1-1" }));
        }
        let no = |code: &str, words: &str| json!({ "errorCode": code, "error": words });
        if token != Some(format!("Bearer {TOKEN}")) || self.manners.forgets_token {
            let token = token.unwrap_or_default();
            let words = format!("Invalid token : {token}");
            return (401, no("RESOURCE_ACCESS_DENIED", &words));
        }
        let parts: Vec<&str> = path.split('/').collect();
        match (question.method.as_str(), parts.as_slice()) {
            ("GET", ["setup"]) => (200, json!({ "gateways": [], "devices": self.devices })),
            ("POST", ["events", "register"]) => {
                let id = format!("listener-{}", self.asked.len());
                self.listeners.insert(id.clone(), Vec::new());
                (200, json!({ "id": id }))
            }
            ("POST", ["events", _, "fetch"]) if self.manners.busy_news => (
                400,
                no("RESOURCE_ACCESS_DENIED", "too many concurrent requests"),
            ),
            ("POST", ["events", id, "fetch"]) => {
                let unknown = no("UNSPECIFIED_ERROR", "No registered event listener.");
                let news = self.listeners.get_mut(*id).map(std::mem::take);
                news.map_or((400, unknown), |news| (200, json!(news)))
            }
            ("POST", ["events", id, "unregister"]) => {
                self.listeners.remove(*id);
                (200, json!([]))
            }
            ("POST", ["exec", "apply"]) => self.apply(&question.body),
            _ => (404, no("INVALID_API_CALL", "No such resource")),
        }
    }

    fn apply(&mut self, body: &str) -> (u16, Value) {
        if self.manners.busy_orders > 0 {
            self.manners.busy_orders -= 1;
            let words = "Execution queue is full on gateway: #1 (soft limit: 10)";
            return (
                400,
                json!({ "errorCode": "EXEC_QUEUE_FULL", "error": words }),
            );
        }
        let order: Value = serde_json::from_str(body).unwrap_or_default();
        let action = &order["actions"][0];
        let command = &action["commands"][0];
        let text = |value: &Value| value.as_str().unwrap_or_default().to_owned();
        self.orders.push((
            text(&action["deviceURL"]),
            text(&command["name"]),
            command["parameters"].clone(),
        ));
        self.count += 1;
        let number = self.count;
        match self.manners.obeys {
            Obeys::AtOnce => {
                self.goes_on(number, "IN_PROGRESS", "");
                self.arrives(number);
            }
            Obeys::Starts => self.goes_on(number, "IN_PROGRESS", ""),
            Obeys::Refuses(why) => self.goes_on(number, "FAILED", why),
            Obeys::Nothing => {}
        }
        (200, json!({ "execId": format!("exec-{number}") }))
    }
}

fn serve(
    listener: TcpListener,
    certificate: ServerConfig,
    inside: Arc<Mutex<Inside>>,
) -> JoinHandle<()> {
    tokio::spawn(async move {
        let acceptor = TlsAcceptor::from(Arc::new(certificate));
        // They end with this task.
        let mut guests = JoinSet::new();
        while let Ok((stream, _)) = listener.accept().await {
            let (acceptor, inside) = (acceptor.clone(), inside.clone());
            guests.spawn(async move {
                let Ok(mut stream) = acceptor.accept(stream).await else {
                    return;
                };
                let mut buffer = Vec::new();
                while let Ok(Some(question)) = next(&mut stream, &mut buffer).await {
                    let slow = inside.lock().manners.slow;
                    if let Some((path, pause)) = slow {
                        if question.path.contains(path) {
                            tokio::time::sleep(pause).await;
                        }
                    }
                    let slow = inside.lock().manners.slow_motors;
                    if let Some((motor, pause)) = slow {
                        if question.body.contains(&format!("1234/{motor}")) {
                            inside.lock().slowed += 1;
                            tokio::time::sleep(pause).await;
                        }
                    }
                    let (status, said) = inside.lock().answer(&question);
                    // A text stands for itself, whatever it is.
                    let said = match said {
                        Value::String(text) => text,
                        said => said.to_string(),
                    };
                    if answer(&mut stream, status, &said).await.is_err() {
                        return;
                    }
                }
            });
        }
    })
}
