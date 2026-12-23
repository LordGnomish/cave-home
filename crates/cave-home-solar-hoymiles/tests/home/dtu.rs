// SPDX-License-Identifier: Apache-2.0
//! A small `OpenDTU`, written from the documentation of its web interface
//! (<https://www.opendtu.solar/firmware/web_api/>).

use cave_home_energy::Address;
use cave_home_energy::testing::{Asked, Device, Reply, TestError, TestHome, quick};
use cave_home_solar_forecast::Site;
use cave_home_solar_hoymiles::home::{OpenDtu, OpenDtuConfig};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;
use time::OffsetDateTime;
use time::macros::datetime;

pub const NOON: OffsetDateTime = datetime!(2021-06-21 13:00 +2);

/// `admin:sunny side`, as HTTP has it.
const LOGIN: &str = "Basic YWRtaW46c3Vubnkgc2lkZQ==";
pub const PASSWORD: &str = "sunny side";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Manner {
    /// The list, and each inverter when it is asked for.
    New,
    /// Everything in the list.
    Old,
    /// It wants the password for everything.
    Locked,
}

struct Model {
    inverters: Vec<Value>,
    manner: Manner,
    /// What it says to everything instead.
    says: Option<Reply>,
    /// So often it has an error instead of the list.
    errors: usize,
    /// What it says to an order that it does not take.
    refuses: Option<Value>,
}

pub struct Dtu {
    pub device: Device,
    model: Arc<Mutex<Model>>,
}

const fn of(value: f64, unit: &'static str) -> (f64, &'static str) {
    (value, unit)
}

fn measures<const N: usize>(values: [(&str, (f64, &str)); N]) -> Value {
    let values = values.into_iter();
    values
        .map(|(name, (value, unit))| (name.to_owned(), json!({ "v": value, "u": unit, "d": 1 })))
        .collect::<serde_json::Map<_, _>>()
        .into()
}

/// An inverter with two panels that makes `power`, and has made these Wh today
/// and these kWh in all.
pub fn inverter(serial: &str, name: &str, power: f64, (day, total): (f64, f64)) -> Value {
    let panel = |label: &str, part: f64| {
        let mut panel = measures([
            ("Power", of(power * part, "W")),
            ("Voltage", of(32.5, "V")),
            ("Current", of(4.25, "A")),
            ("YieldDay", of(day * part, "Wh")),
            ("YieldTotal", of(total * part, "kWh")),
            ("Irradiation", of(50.0, "%")),
        ]);
        panel["name"] = json!({ "u": label });
        panel
    };
    json!({
        "serial": serial,
        "name": name,
        "order": 0,
        "data_age": 3,
        "poll_enabled": true,
        "reachable": true,
        "producing": power > 0.0,
        "limit_relative": 100,
        "limit_absolute": 800,
        "AC": { "0": measures([
            ("Power", of(power, "W")),
            ("Voltage", of(231.5, "V")),
            ("Current", of(2.61, "A")),
            ("Frequency", of(49.99, "Hz")),
            ("PowerFactor", of(1.0, "")),
        ]) },
        "DC": { "0": panel("", 0.75), "1": panel("Balcony", 0.25) },
        "INV": { "0": measures([
            ("Power DC", of(power * 1.05, "W")),
            ("YieldDay", of(day, "Wh")),
            ("YieldTotal", of(total, "kWh")),
            ("Temperature", of(38.5, "°C")),
            ("Efficiency", of(95.238, "%")),
        ]) },
        "events": 1
    })
}

/// The same when it does not answer: what is measured is 0, and what it has
/// made is kept.
pub fn silent(mut inverter: Value) -> Value {
    inverter["reachable"] = json!(false);
    inverter["producing"] = json!(false);
    for part in ["AC", "INV"] {
        for (name, value) in inverter[part]["0"].as_object_mut().into_iter().flatten() {
            if !name.starts_with("Yield") {
                value["v"] = json!(0);
            }
        }
    }
    inverter
}

impl Dtu {
    pub async fn start(manner: Manner, inverters: Vec<Value>) -> Result<Self, TestError> {
        let model = Arc::new(Mutex::new(Model {
            inverters,
            manner,
            says: None,
            errors: 0,
            refuses: None,
        }));
        let answers = model.clone();
        let device = Device::plug_in(move |asked| answers.lock().answer(asked)).await?;
        Ok(Self { device, model })
    }

    pub fn has(&self, inverters: Vec<Value>) {
        self.model.lock().inverters = inverters;
    }

    pub fn says(&self, says: Option<Reply>) {
        self.model.lock().says = says;
    }

    /// Have an error the next time somebody asks for the list.
    pub fn has_an_error(&self) {
        self.model.lock().errors = 1;
    }

    pub fn refuses(&self, answer: Option<Value>) {
        self.model.lock().refuses = answer;
    }

    pub fn is(&self, manner: Manner) {
        self.model.lock().manner = manner;
    }
}

impl Model {
    fn answer(&mut self, asked: &Asked) -> Reply {
        if let Some(says) = &self.says {
            return says.clone();
        }
        if self.errors > 0 {
            self.errors -= 1;
            return Reply::With(500, String::new());
        }
        let is_open = asked.header("authorization") == Some(LOGIN);
        if !is_open && (self.manner == Manner::Locked || asked.what.starts_with("POST")) {
            return Reply::With(401, String::new());
        }
        let list = |inverters: Vec<Value>| {
            let answer = json!({ "inverters": inverters, "hints": { "time_sync": false } });
            Reply::With(200, answer.to_string())
        };
        let mut inverters = self.inverters.clone();
        match asked.what.as_str() {
            "GET /api/livedata/status" => {
                if self.manner != Manner::Old {
                    for inverter in &mut inverters {
                        for part in ["AC", "DC", "INV", "events"] {
                            inverter
                                .as_object_mut()
                                .map(|inverter| inverter.remove(part));
                        }
                    }
                }
                list(inverters)
            }
            "POST /api/limit/config" => self.order(&asked.body),
            what => {
                let serial = what.strip_prefix("GET /api/livedata/status?inv=");
                let Some(serial) = serial else {
                    return Reply::With(404, String::new());
                };
                inverters.retain(|inverter| inverter["serial"] == serial);
                list(inverters)
            }
        }
    }

    fn order(&mut self, form: &str) -> Reply {
        if let Some(answer) = &self.refuses {
            return Reply::With(200, answer.to_string());
        }
        let order = form.strip_prefix("data=").unwrap_or_default();
        let order: Value = serde_json::from_str(order).unwrap_or_default();
        for inverter in &mut self.inverters {
            if inverter["serial"] == order["serial"] && order["limit_type"] == 1 {
                inverter["limit_relative"] = order["limit_value"].clone();
            }
        }
        let answer = json!({ "type": "success", "message": "Settings saved!" });
        Reply::With(200, answer.to_string())
    }
}

pub fn home() -> Result<TestHome, TestError> {
    TestHome::at(NOON, "Europe/Berlin")
}

pub fn config(dtu: &Dtu) -> Result<OpenDtuConfig, TestError> {
    Ok(OpenDtuConfig {
        site: Some(Site::new(52.5, 13.4)?),
        pace: quick(),
        ..OpenDtuConfig::at(Address::read(&dtu.device.address.to_string(), 80)?)
    })
}

pub fn ask(home: &TestHome, dtu: &Dtu) -> Result<OpenDtu, TestError> {
    Ok(OpenDtu::start(config(dtu)?, &home.home)?)
}
