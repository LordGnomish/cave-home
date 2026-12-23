// SPDX-License-Identifier: Apache-2.0
//! A heat pump behind a bridge that behaves as the documentation of `Open3E`
//! says: it answers what it is asked for, writes what it is told, and says on
//! its topic `LWT` whether it is there. The values are made up.

use crate::support::{TestError, TestResult, within};
use crate::wire::{Hello, Wire};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use tokio::sync::{Notify, mpsc, oneshot};
use tokio::task::JoinHandle;

/// What it does with a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    Willing,
    /// It takes the command and goes on as before.
    Stubborn,
    /// It says that it has not carried it out.
    Guarded,
}

pub struct Model {
    /// The data points it has, by number, each with its name.
    pub points: BTreeMap<u64, (&'static str, Value)>,
    pub mood: Mood,
    /// Whether a message has all fields of a data point, as with `-j`.
    pub is_json: bool,
    /// What it has been told.
    pub written: Vec<Value>,
}

fn sensor(actual: f64) -> Value {
    json!({
        "Actual": actual, "Minimum": actual - 1.0, "Maximum": actual + 1.0, "Average": actual,
        "SensorStatus": { "ID": 0, "Text": "no_error" },
    })
}

pub fn word(id: u8, text: &str) -> Value {
    json!({ "ID": id, "Text": text })
}

/// A heat pump on a day in winter: one circuit for the floors, hot water, and
/// no thermometer in the rooms.
pub fn winter() -> Model {
    let energy = |today: f64, year: f64| {
        json!({
            "Today": today, "Past7Days": today * 7.0, "CurrentMonth": today * 20.0,
            "PastMonth": today * 25.0, "CurrentYear": year, "PastYear": year * 1.1,
        })
    };
    let points = [
        (
            265,
            "ErrorDtcList",
            json!({ "Count": 0, "ListEntries": [] }),
        ),
        (268, "FlowTemperatureSensor", sensor(31.4)),
        (269, "ReturnTemperatureSensor", sensor(27.9)),
        (271, "DomesticHotWaterSensor", sensor(46.2)),
        (274, "OutsideTemperatureSensor", sensor(-3.5)),
        (284, "MixerOneCircuitFlowTemperatureSensor", sensor(30.8)),
        (396, "DomesticHotWaterTemperatureSetpoint", json!(47.0)),
        (
            424,
            "MixerOneCircuitRoomTemperatureSetpoint",
            json!({ "Comfort": 22.5, "Standard": 21.0, "Reduced": 18.0, "Increased": 0.0, "Duration": 0 }),
        ),
        (
            543,
            "SmartGridReadyConsolidator",
            json!({ "Unknown1": "00", "OperatingStatus": 2, "ExternalOperatingStatus": 2, "Unknown3": "00" }),
        ),
        (548, "EnergyConsumptionCentralHeating", energy(12.0, 2100.0)),
        (565, "EnergyConsumptionDomesticHotWater", energy(3.0, 700.0)),
        (
            880,
            "MixerOneCircuitCentralHeatingCurve",
            json!({ "Gradient": 0.6, "Level": 2.0, "BasePoint": 0.0 }),
        ),
        (
            1007,
            "CurrentQuickMode",
            json!({ "OpMode": 0, "Required": "off", "Unknown": "0000" }),
        ),
        (1211, "GeneratedCentralHeatingOutput", energy(45.0, 9000.0)),
        (1391, "GeneratedDomesticHotWaterOutput", energy(9.0, 2200.0)),
        (
            1415,
            "MixerOneCircuitOperationState",
            json!({ "Mode": word(1, "Heating"), "State": word(2, "Heating Normal") }),
        ),
        (2320, "DomesticHotWaterStatus", word(0, "Idle")),
        (2346, "CompressorSpeedPercent", json!(42.0)),
        (
            2351,
            "HeatPumpCompressor",
            json!({ "PowerState": word(1, "On"), "ErrorState": 0 }),
        ),
        (
            2369,
            "HeatPumpCompressorStatistical",
            json!({ "RpsMin": 20.0, "RpsMax": 80.0, "RpsAvg": 45.0, "starts": 1412.0, "hours": 6120.0 }),
        ),
        (
            2488,
            "CurrentElectricalPowerConsumptionSystem",
            json!(1150.0),
        ),
        (2496, "CurrentThermalCapacitySystem", json!(4300.0)),
        (
            2540,
            "NoiseReductionSettings",
            json!({ "Release": 1, "Enabled": 0, "Unknown_2_4": "000000", "Level": 0 }),
        ),
        (
            2806,
            "RefrigerationCircuitOperationMode",
            json!({ "Mode": 1, "State": word(2, "Heating") }),
        ),
    ];
    Model {
        points: points
            .into_iter()
            .map(|(number, name, value)| (number, (name, value)))
            .collect(),
        mood: Mood::Willing,
        is_json: false,
        written: Vec::new(),
    }
}

/// The bridge, connected to the broker.
pub struct Vitocal {
    model: Arc<Mutex<Model>>,
    /// Data points to say without being asked.
    says: mpsc::UnboundedSender<u64>,
    news: Arc<Notify>,
    goodbye: Option<oneshot::Sender<bool>>,
    running: JoinHandle<TestResult>,
}

impl Vitocal {
    /// Connect to the broker at `address`.
    pub async fn connect(address: SocketAddr, model: Model) -> Result<Self, TestError> {
        Self::at(address, Arc::new(Mutex::new(model))).await
    }

    async fn at(address: SocketAddr, model: Arc<Mutex<Model>>) -> Result<Self, TestError> {
        let hello = Hello {
            client_id: "open3e",
            will_topic: "open3e/LWT",
            will_payload: "offline",
            will_is_retained: true,
        };
        let mut wire = within("the connection", Wire::connect(address, &hello)).await??;
        wire.subscribe("open3e/cmnd").await?;
        wire.publish("open3e/LWT", "online", true).await?;
        let (says, to_say) = mpsc::unbounded_channel();
        let (goodbye, leaves) = oneshot::channel();
        let news = Arc::new(Notify::new());
        let running = tokio::spawn(run(wire, model.clone(), to_say, leaves, news.clone()));
        Ok(Self {
            model,
            says,
            news,
            goodbye: Some(goodbye),
            running,
        })
    }

    fn model(&self) -> MutexGuard<'_, Model> {
        self.model.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Look at it, or change it.
    pub fn with<T>(&self, look: impl FnOnce(&mut Model) -> T) -> T {
        look(&mut self.model())
    }

    /// Something changes in it, and the bridge says so.
    pub fn changes(&self, number: u64, path: &str, value: Value) {
        self.with(|model| {
            if let Some((_, point)) = model.points.get_mut(&number) {
                if let Some(place) = point.pointer_mut(path) {
                    *place = value;
                }
            }
        });
        let _ = self.says.send(number);
    }

    /// What it has been told until now.
    pub fn written(&self) -> Vec<Value> {
        self.with(|model| model.written.clone())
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

    /// The box loses its power, or says goodbye. Returns what it was.
    pub async fn goes(mut self) -> Result<Model, TestError> {
        if let Some(goodbye) = self.goodbye.take() {
            let _ = goodbye.send(true);
        }
        within("the end of the bridge", self.running).await???;
        let model = Arc::into_inner(self.model).ok_or("somebody else has it")?;
        Ok(model.into_inner().unwrap_or_else(PoisonError::into_inner))
    }
}

async fn run(
    mut wire: Wire,
    model: Arc<Mutex<Model>>,
    mut to_say: mpsc::UnboundedReceiver<u64>,
    mut leaves: oneshot::Receiver<bool>,
    news: Arc<Notify>,
) -> TestResult {
    loop {
        let say: Vec<(String, String)> = tokio::select! {
            _ = &mut leaves => return Ok(()),
            Some(number) = to_say.recv() => {
                let model = model.lock().unwrap_or_else(PoisonError::into_inner);
                said(&model, number)
            }
            packet = wire.packet() => {
                let Some(packet) = packet? else { return Ok(()) };
                // Everything else is an answer to a keep-alive.
                let heard = wire.take_in(packet).await?;
                if heard.retained {
                    // It would be carried out again whenever the bridge connects.
                    return Err("a command that is kept".into());
                }
                let request: Value = serde_json::from_str(&heard.payload)?;
                let mut model = model.lock().unwrap_or_else(PoisonError::into_inner);
                answer(&mut model, &request)
            }
        };
        for (topic, payload) in say {
            wire.publish(&topic, &payload, false).await?;
        }
        news.notify_one();
    }
}

/// Everything that is said about a data point: nothing if there is none.
fn said(model: &Model, number: u64) -> Vec<(String, String)> {
    let Some((name, value)) = model.points.get(&number) else {
        return Vec::new();
    };
    let topic = format!("open3e/{name}");
    if model.is_json {
        return vec![(topic, value.to_string())];
    }
    let mut all = Vec::new();
    split(topic, value, &mut all);
    all
}

/// Each single value on a topic of its own.
fn split(topic: String, value: &Value, all: &mut Vec<(String, String)>) {
    match value {
        Value::Object(fields) => {
            for (name, value) in fields {
                split(format!("{topic}/{name}"), value, all);
            }
        }
        Value::Array(list) => {
            for (place, value) in list.iter().enumerate() {
                split(format!("{topic}/{place}"), value, all);
            }
        }
        Value::String(text) => all.push((topic, text.clone())),
        other => all.push((topic, other.to_string())),
    }
}

fn answer(model: &mut Model, request: &Value) -> Vec<(String, String)> {
    let data = request["data"].as_array().cloned().unwrap_or_default();
    if request["mode"] == "read" {
        let numbers: Vec<u64> = data.iter().filter_map(Value::as_u64).collect();
        return numbers.iter().flat_map(|one| said(model, *one)).collect();
    }
    model.written.push(request["data"].clone());
    match model.mood {
        Mood::Guarded => {
            return vec![(
                "open3e/ERR".to_owned(),
                "command not executed: held".to_owned(),
            )];
        }
        Mood::Stubborn => return Vec::new(),
        Mood::Willing => {}
    }
    for wish in &data {
        carry_out(model, &wish[0], &wish[1]);
    }
    Vec::new()
}

fn carry_out(model: &mut Model, place: &Value, value: &Value) {
    let place = place
        .as_str()
        .map_or_else(|| place.to_string(), str::to_owned);
    // The wish for hot water shows up in the state of it.
    if place == "1006" {
        if let Some((_, state)) = model.points.get_mut(&1007) {
            *state = value.clone();
        }
        return;
    }
    let (number, field) = place
        .split_once('.')
        .map_or((place.as_str(), None), |(number, field)| {
            (number, Some(field))
        });
    let Some((_, point)) = number
        .parse()
        .ok()
        .and_then(|one| model.points.get_mut(&one))
    else {
        return;
    };
    let old = match field {
        Some(field) => &mut point[field],
        None => point,
    };
    if old.get("Text").is_some() {
        old["Text"] = value.clone();
    } else {
        *old = value.clone();
    }
}
