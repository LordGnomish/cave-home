// SPDX-License-Identifier: Apache-2.0
//! The maker's side: a server that signs people in, answers what it is asked
//! about a heat pump and takes commands. The heat pump and its values are made
//! up.

use crate::support::{TestError, TestResult, within};
use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use cave_home_hvac::home::{MakerSettings, Servers};
use ring::digest::{SHA256, digest};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::Notify;
use tokio::task::JoinHandle;

/// The heat pump that is there unless a test says otherwise.
const GATEWAY: &str = "7571381000000001";

pub const CLIENT: &str = "client-of-the-test";

/// How it answers a question about the heat pump.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mood {
    Willing,
    /// With this status and text.
    Says(u16, String),
    /// Not at all: it takes the question and keeps the line open.
    Silent,
    /// With more than anybody wants to read.
    Endless,
}

pub struct Model {
    pub mood: Mood,
    /// How it answers a command, if not as it is.
    pub command_mood: Mood,
    /// Whether a command shows up in what it says about the heat pump.
    pub is_prompt: bool,
    pub features: Vec<Value>,
    pub status: &'static str,
    /// Tokens are numbered: only the last ones are good.
    pub tokens: u32,
    pub is_signed_out: bool,
    /// Those from this one on are good as well, as with several accounts.
    pub good_from: Option<u32>,
    /// The one that came with the last question.
    pub last_access: String,
    /// What it says instead of handing out tokens (RFC 6749, 5.2).
    pub token_error: Option<&'static str>,
    /// Where the heat pump of the account is, or none.
    pub gateway: Option<&'static str>,
    /// It does not answer questions that begin like this for the account.
    pub not_paid_for: Option<&'static str>,
    /// The id of a second heat pump, about which it does not say anything.
    pub another: Option<&'static str>,
    /// How often somebody has asked for tokens.
    pub token_requests: u32,
    pub lasts: i64,
    /// Whether new tokens bring a new one to renew them with.
    pub is_rotating: bool,
    /// The codes of browsers that have signed in, each with its challenge.
    pub codes: BTreeMap<String, String>,
    /// The questions, and the commands with what they say.
    pub questions: Vec<String>,
    pub commands: Vec<(String, Value)>,
}

fn feature(name: &str, properties: &Value, commands: &Value) -> Value {
    json!({
        "feature": name, "apiVersion": 1, "isEnabled": true, "isReady": true,
        "properties": properties, "commands": commands,
    })
}

fn value(value: impl Into<Value>, unit: &str) -> Value {
    json!({ "value": { "type": "number", "value": value.into(), "unit": unit } })
}

fn number(param: &str, min: f64, max: f64, stepping: f64) -> Value {
    json!({ "isExecutable": true, "params": {
        param: { "type": "number", "required": true, "constraints": { "min": min, "max": max, "stepping": stepping } },
    } })
}

fn active(is_active: bool) -> Value {
    json!({ "active": { "type": "boolean", "value": is_active } })
}

/// The programmes of the first circuit.
const PROGRAMS: &str = "heating.circuits.0.operating.programs";

/// Those of the heat pump itself: what it measures and counts.
fn machine() -> Vec<Value> {
    let celsius = |name: &str, degrees: f64| (name.to_owned(), value(degrees, "celsius"));
    let sums = |name: &str, today: f64, year: f64| {
        let of = |sum: f64| json!({ "value": sum, "unit": "kilowattHour" });
        let sums = json!({ "currentDay": of(today), "currentYear": of(year) });
        (format!("heating.{name}"), sums)
    };
    let says = |name: &str, properties: Value| (name.to_owned(), properties);
    let statistics = json!({ "starts": { "value": 2210 }, "hours": { "value": 8123 } });
    let all = [
        says(
            "device.serial",
            json!({ "value": { "value": "7000000000000001" } }),
        ),
        says(
            "device.messages.errors.raw",
            json!({ "entries": { "value": [] } }),
        ),
        celsius("heating.sensors.temperature.outside", -2.4),
        celsius("heating.sensors.temperature.return", 28.1),
        celsius("heating.boiler.sensors.temperature.commonSupply", 33.0),
        celsius("heating.dhw.sensors.temperature.dhwCylinder", 48.3),
        says("heating.compressors.0", active(true)),
        says("heating.compressors.0.statistics", statistics),
        says("heating.power.consumption.current", value(1.2, "kilowatt")),
        says("heating.heat.production.current", value(4600, "watt")),
        sums("power.consumption.summary.heating", 10.0, 2000.0),
        sums("power.consumption.summary.dhw", 2.0, 500.0),
        sums("heat.production.summary.heating", 40.0, 8000.0),
        sums("heat.production.summary.dhw", 5.0, 1500.0),
        says("heating.spf.total", value(3.9, "")),
        says("heating.outdoor.defrosting", active(false)),
        says("heating.dhw.charging", active(false)),
        says("heating.noise.reduction.levels.notReduced", active(false)),
        says(
            "heating.noise.reduction.levels.slightlyReduced",
            active(true),
        ),
        // One that nobody has seen before.
        says(
            "heating.something.new",
            json!({ "value": { "value": { "a": [1] } } }),
        ),
    ];
    let all = all.into_iter();
    all.map(|(name, properties)| feature(&name, &properties, &json!({})))
        .collect()
}

/// Those of the hot water and of the one heating circuit that take commands,
/// and what belongs to them.
fn circuit() -> Vec<Value> {
    let none = json!({});
    let switch = json!({ "activate": { "params": {} }, "deactivate": { "params": {} } });
    let warm = number("targetTemperature", 3.0, 37.0, 1.0);
    let mut comfort = switch.clone();
    comfort["setTemperature"] = warm.clone();
    let warm = json!({ "setTemperature": warm });
    let program = |name: &str, degrees: f64, commands: &Value| {
        let properties =
            json!({ "active": { "value": false }, "temperature": { "value": degrees } });
        feature(&format!("{PROGRAMS}.{name}"), &properties, commands)
    };
    let modes = json!({ "enum": ["dhw", "dhwAndHeating", "standby"] });
    let modes = json!({ "setMode": { "params": { "mode": { "constraints": modes } } } });
    let hot_water = json!({ "setTargetTemperature": number("temperature", 10.0, 60.0, 1.0) });
    let word = |word: &str| json!({ "value": { "type": "string", "value": word } });
    let own = |name: &str, properties: &Value, commands: &Value| {
        feature(&format!("heating.circuits.0{name}"), properties, commands)
    };
    let curve = json!({ "slope": { "value": 0.7 }, "shift": { "value": -1 } });
    vec![
        feature("heating.dhw.oneTimeCharge", &active(false), &switch),
        feature(
            "heating.dhw.temperature.main",
            &value(50, "celsius"),
            &hot_water,
        ),
        own("", &json!({ "name": { "value": "Floors" } }), &none),
        own(".operating.modes.active", &word("dhwAndHeating"), &modes),
        own(".operating.programs.active", &word("normal"), &none),
        program("comfort", 24.0, &comfort),
        program("normal", 21.0, &warm),
        program("reduced", 17.0, &warm),
        program("eco", 19.0, &switch),
        own(".sensors.temperature.room", &value(20.4, "celsius"), &none),
        own(
            ".sensors.temperature.supply",
            &value(32.2, "celsius"),
            &none,
        ),
        own(".heating.curve", &curve, &none),
        own(
            ".circulation.pump",
            &json!({ "status": { "value": "on" } }),
            &none,
        ),
        // One that cannot be read.
        json!({ "feature": 7 }),
    ]
}

/// A heat pump on a day in winter, with one circuit.
pub fn winter() -> Model {
    Model {
        mood: Mood::Willing,
        command_mood: Mood::Willing,
        is_prompt: true,
        features: [machine(), circuit()].concat(),
        status: "Online",
        tokens: 0,
        is_signed_out: false,
        good_from: None,
        last_access: String::new(),
        token_error: None,
        gateway: Some(GATEWAY),
        not_paid_for: None,
        another: None,
        token_requests: 0,
        lasts: 3600,
        is_rotating: true,
        codes: BTreeMap::new(),
        questions: Vec::new(),
        commands: Vec::new(),
    }
}

impl Model {
    fn find(&mut self, name: &str) -> Option<&mut Value> {
        let mut features = self.features.iter_mut();
        features.find(|feature| feature["feature"] == name)
    }

    /// Set a property of a feature.
    pub fn set(&mut self, name: &str, property: &str, value: Value) {
        if let Some(feature) = self.find(name) {
            feature["properties"][property]["value"] = value;
        }
    }

    /// Have a feature take a command with these words, or numbers.
    pub fn offer(&mut self, name: &str, command: &str, param: &str, constraints: &Value) {
        if let Some(feature) = self.find(name) {
            feature["commands"][command]["params"][param]["constraints"] = constraints.clone();
        }
    }

    fn carry_out(&mut self, name: &str, command: &str, body: &Value) {
        match command {
            "setTargetTemperature" => self.set(name, "value", body["temperature"].clone()),
            "setTemperature" => self.set(name, "temperature", body["targetTemperature"].clone()),
            "setMode" => self.set(name, "value", body["mode"].clone()),
            "activate" | "deactivate" => {
                let is_active = command == "activate";
                self.set(name, "active", json!(is_active));
                if let Some(program) = name.strip_prefix(&format!("{PROGRAMS}.")) {
                    let now = if is_active { program } else { "normal" };
                    self.set(&format!("{PROGRAMS}.active"), "value", json!(now));
                }
            }
            _ => {}
        }
    }
}

pub struct Portal {
    pub address: SocketAddr,
    model: Arc<Mutex<Model>>,
    news: Arc<Notify>,
    serving: JoinHandle<()>,
}

impl Drop for Portal {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

impl Portal {
    pub async fn open(model: Model) -> Result<Self, TestError> {
        let listener = TcpListener::bind("127.0.0.1:0").await?;
        let address = listener.local_addr()?;
        let (model, news) = (Arc::new(Mutex::new(model)), Arc::new(Notify::new()));
        let (shared, teller) = (model.clone(), news.clone());
        let serving = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let (model, news) = (shared.clone(), teller.clone());
                tokio::spawn(async move { serve(stream, &model, &news).await.is_ok() });
            }
        });
        Ok(Self {
            address,
            model,
            news,
            serving,
        })
    }

    /// The settings with which the home asks here.
    pub fn settings(&self) -> MakerSettings {
        let at = |path: &str| format!("http://{}{path}", self.address);
        MakerSettings {
            data_goes_to_the_maker: true,
            servers: Servers {
                authorize: at("/authorize"),
                token: at("/token"),
                api: at("/iot/v2"),
            },
            ..MakerSettings::new(CLIENT)
        }
    }

    fn model(&self) -> MutexGuard<'_, Model> {
        self.model.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Look at it, or change it.
    pub fn with<T>(&self, look: impl FnOnce(&mut Model) -> T) -> T {
        look(&mut self.model())
    }

    pub fn commands(&self) -> Vec<(String, Value)> {
        self.with(|model| model.commands.clone())
    }

    /// Wait until `is_so`.
    pub async fn until(
        &self,
        what: &str,
        is_so: impl Fn(&Model) -> bool + Send + Sync,
    ) -> TestResult {
        within(what, async {
            while !self.with(|model| is_so(model)) {
                self.news.notified().await;
            }
        })
        .await
    }

    /// Somebody opens `address` in a browser, signs in and agrees. Returns the
    /// address the browser goes to then.
    pub fn sign_in(&self, address: &str) -> Result<String, TestError> {
        let address = reqwest::Url::parse(address)?;
        let query: BTreeMap<String, String> = address.query_pairs().into_owned().collect();
        let of = |name: &str| query.get(name).cloned().ok_or_else(|| format!("no {name}"));
        assert_eq!(of("response_type")?, "code");
        assert_eq!(of("client_id")?, CLIENT);
        assert_eq!(of("scope")?, "IoT offline_access");
        assert_eq!(of("code_challenge_method")?, "S256");
        let code = self.with(|model| {
            let code = format!("code-{}", model.codes.len() + 1);
            let challenge = of("code_challenge")?;
            model.codes.insert(code.clone(), challenge);
            Ok::<_, String>(code)
        })?;
        Ok(format!(
            "{}?code={code}&state={}",
            of("redirect_uri")?,
            of("state")?
        ))
    }
}

async fn serve(mut stream: TcpStream, model: &Mutex<Model>, news: &Notify) -> TestResult {
    let mut received = Vec::new();
    loop {
        let Some((head, body)) = request(&mut stream, &mut received).await? else {
            return Ok(());
        };
        let mut words = head.split_whitespace();
        let method = words.next().unwrap_or_default().to_owned();
        let path = words.next().unwrap_or_default().to_owned();
        let access = head.lines().find_map(|line| {
            let (name, value) = line.split_once(": Bearer ")?;
            name.eq_ignore_ascii_case("authorization")
                .then(|| value.to_owned())
        });
        let mood = answer(
            &mut model.lock().unwrap_or_else(PoisonError::into_inner),
            &method,
            &path,
            access.as_deref(),
            &body,
        );
        news.notify_one();
        match mood {
            Mood::Willing => {}
            Mood::Says(status, text) => {
                let head = format!(
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n",
                    text.len()
                );
                stream.write_all(head.as_bytes()).await?;
                stream.write_all(text.as_bytes()).await?;
            }
            Mood::Silent => std::future::pending().await,
            Mood::Endless => {
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n")
                    .await?;
                let mut chunk = b"1000\r\n".to_vec();
                chunk.resize(chunk.len() + 0x1000, b' ');
                chunk.extend_from_slice(b"\r\n");
                loop {
                    stream.write_all(&chunk).await?;
                }
            }
        }
    }
}

/// The next request: its first lines, and its body.
async fn request(
    stream: &mut TcpStream,
    received: &mut Vec<u8>,
) -> Result<Option<(String, String)>, TestError> {
    loop {
        let end = received.windows(4).position(|end| end == b"\r\n\r\n");
        if let Some(end) = end {
            let head = String::from_utf8(received[..end].to_vec())?;
            let length = head.lines().find_map(|line| {
                let (name, value) = line.split_once(": ")?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.parse::<usize>().ok())?
            });
            let whole = end + 4 + length.unwrap_or(0);
            if received.len() >= whole {
                let body = String::from_utf8(received[end + 4..whole].to_vec())?;
                received.drain(..whole);
                return Ok(Some((head, body)));
            }
        }
        let mut part = [0; 4096];
        let length = stream.read(&mut part).await?;
        if length == 0 {
            return Ok(None);
        }
        received.extend_from_slice(&part[..length]);
    }
}

fn says(status: u16, answer: &Value) -> Mood {
    Mood::Says(status, answer.to_string())
}

fn answer(model: &mut Model, method: &str, path: &str, access: Option<&str>, body: &str) -> Mood {
    if path == "/token" {
        return token(model, body);
    }
    let number = access.and_then(|access| access.strip_prefix("access-")?.parse().ok());
    let is_good = number.is_some_and(|number: u32| {
        number == model.tokens
            || (model.good_from.is_some_and(|first| number >= first) && number < model.tokens)
    });
    access
        .unwrap_or_default()
        .clone_into(&mut model.last_access);
    if !is_good || model.tokens == 0 {
        return says(401, &json!({ "statusCode": 401, "error": "EXPIRED TOKEN" }));
    }
    let Some(path) = path.strip_prefix("/iot/v2") else {
        return says(404, &json!({}));
    };
    let device = model.gateway.unwrap_or("none");
    let device = &format!("/features/installations/4711/gateways/{device}/devices/0/features/");
    if method == "GET" {
        model.questions.push(path.to_owned());
        if model.mood != Mood::Willing {
            return model.mood.clone();
        }
        if model
            .not_paid_for
            .is_some_and(|begin| path.starts_with(begin))
        {
            return says(
                403,
                &json!({ "statusCode": 403, "errorType": "PACKAGE_NOT_PAID_FOR" }),
            );
        }
        if path == "/equipment/installations?includeGateways=true" {
            let mut devices = json!([
                { "id": "gateway", "modelId": "Heatbox2", "status": "Online", "deviceType": "vitoconnect" },
                { "id": "0", "modelId": "E3_Vitocal_250A", "status": model.status, "deviceType": "heating" },
                { "id": "../0", "modelId": "Odd", "status": "Online", "deviceType": "heating" },
            ]);
            if let Some(id) = model.another {
                devices[2] = json!({ "id": id, "modelId": "Other", "deviceType": "heating" });
            }
            let gateways = model.gateway.into_iter();
            let gateways =
                gateways.map(|serial| json!({ "serial": serial, "devices": devices.clone() }));
            let gateways: Vec<Value> = gateways.collect();
            return says(
                200,
                &json!({ "data": [{ "id": 4711, "gateways": gateways }] }),
            );
        }
        return if path == *device {
            says(200, &json!({ "data": model.features }))
        } else {
            says(404, &json!({ "statusCode": 404 }))
        };
    }
    let command = path
        .strip_prefix(device.as_str())
        .and_then(|rest| rest.split_once("/commands/"));
    let (Some((feature, command)), Ok(body)) = (command, serde_json::from_str::<Value>(body))
    else {
        return says(404, &json!({ "statusCode": 404 }));
    };
    model
        .commands
        .push((format!("{feature}/{command}"), body.clone()));
    if model.command_mood != Mood::Willing {
        return model.command_mood.clone();
    }
    if model.is_prompt {
        model.carry_out(feature, command, &body);
    }
    says(
        200,
        &json!({ "data": { "success": true, "reason": "COMMAND_EXECUTION_SUCCESS" } }),
    )
}

fn token(model: &mut Model, body: &str) -> Mood {
    model.token_requests += 1;
    if let Some(error) = model.token_error {
        return says(400, &json!({ "error": error }));
    }
    let refused = says(400, &json!({ "error": "invalid_grant" }));
    let Ok(form) = reqwest::Url::parse(&format!("http://localhost/?{body}")) else {
        return refused;
    };
    let form: BTreeMap<String, String> = form.query_pairs().into_owned().collect();
    let of = |name: &str| form.get(name).map(String::as_str).unwrap_or_default();
    let is_right = of("client_id") == CLIENT
        && !model.is_signed_out
        && match of("grant_type") {
            "authorization_code" => {
                let verifier = digest(&SHA256, of("code_verifier").as_bytes());
                // A code is good once.
                model.codes.remove(of("code")) == Some(URL_SAFE_NO_PAD.encode(verifier))
            }
            "refresh_token" if model.is_rotating => {
                of("refresh_token") == format!("refresh-{}", model.tokens)
            }
            "refresh_token" => of("refresh_token") == "refresh-1",
            _ => false,
        };
    if !is_right {
        return refused;
    }
    model.tokens += 1;
    let number = model.tokens;
    let mut granted = json!({
        "access_token": format!("access-{number}"), "token_type": "Bearer", "expires_in": model.lasts,
    });
    if model.is_rotating || number == 1 {
        granted["refresh_token"] = json!(format!("refresh-{number}"));
    }
    says(200, &granted)
}
