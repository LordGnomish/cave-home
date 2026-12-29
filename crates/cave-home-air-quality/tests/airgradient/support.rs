// SPDX-License-Identifier: Apache-2.0
//! A monitor that this test is.

use cave_home_air_quality::airgradient::{Monitor, MonitorConfig};
use cave_home_energy::Address;
use cave_home_energy::testing::{Device, Reply, TestError, TestHome, quick};
use parking_lot::Mutex;
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::Duration;
use time::macros::datetime;

pub const OLDER: &str = "/measures/current";
pub const NEWER: &str = "/api/v1/measures";

pub fn reply(said: &Value) -> Reply {
    Reply::With(200, said.to_string())
}

/// A monitor that answers at one of the two addresses.
pub struct Desk {
    pub device: Device,
    says: Arc<Mutex<Reply>>,
}

impl Desk {
    pub async fn new(path: &'static str, said: &Value) -> Result<Self, TestError> {
        let says = Arc::new(Mutex::new(reply(said)));
        let answer = says.clone();
        let device = Device::plug_in(move |asked| {
            if asked.what == format!("GET {path}") {
                answer.lock().clone()
            } else {
                Reply::With(404, String::new())
            }
        });
        Ok(Self {
            device: device.await?,
            says,
        })
    }

    pub fn says(&self, reply: Reply) {
        *self.says.lock() = reply;
    }

    pub fn config(&self) -> Result<MonitorConfig, TestError> {
        let address = Address::read(&self.device.address.to_string(), 80)?;
        Ok(MonitorConfig {
            pace: quick(),
            silent_after: Duration::ZERO,
            ..MonitorConfig::at(address)
        })
    }
}

/// What a monitor indoors says.
pub fn indoors(co2: i64) -> Value {
    json!({
        "wifi": -50, "serialno": "02005e005301", "rco2": co2, "pm01": 1, "pm02": 2, "pm10": 3,
        "atmp": 21.5, "rhum": 45, "tvocIndex": 100, "noxIndex": 1, "boot": 3,
        "firmware": "3.1.4", "model": "I-9PSL",
    })
}

pub fn home() -> Result<TestHome, TestError> {
    TestHome::at(datetime!(2027-01-05 12:00 +1), "Europe/Vienna")
}

pub fn start(config: MonitorConfig, home: &TestHome) -> Result<Monitor, TestError> {
    Ok(Monitor::start(config, &home.home)?)
}
