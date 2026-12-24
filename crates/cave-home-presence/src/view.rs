// SPDX-License-Identifier: Apache-2.0
//! What the home shows: a state and its attributes, by the names Home
//! Assistant has for them.

use cave_home_hub::Attributes;
use serde_json::Value;

pub const DEVICE_TRACKER: &str = "device_tracker";
pub const PERSON: &str = "person";
pub const ZONE: &str = "zone";

pub const HOME: &str = "home";
pub const NOT_HOME: &str = "not_home";
pub const UNKNOWN: &str = "unknown";
pub const UNAVAILABLE: &str = "unavailable";

pub const LATITUDE: &str = "latitude";
pub const LONGITUDE: &str = "longitude";
pub const GPS_ACCURACY: &str = "gps_accuracy";
pub const IN_ZONES: &str = "in_zones";
pub const SOURCE_TYPE: &str = "source_type";
/// The source type of a device that says where it is.
pub const GPS: &str = "gps";
/// That of one that is in a network or not.
pub const ROUTER: &str = "router";
/// Whether a device is known by its position or by a connection.
pub const TRACKING_TYPE: &str = "tracking_type";
pub const POSITION: &str = "position";
pub const CONNECTION: &str = "connection";

/// A state with its attributes.
#[derive(Clone, PartialEq, Eq)]
pub struct View {
    pub state: String,
    pub attributes: Attributes,
}

/// The zones that something with `attributes` says it is in, if it says that.
pub fn in_zones(attributes: &Attributes) -> Option<Vec<String>> {
    let zones = attributes.get(IN_ZONES)?.as_array()?;
    let zones = zones.iter().filter_map(Value::as_str);
    Some(zones.map(str::to_owned).collect())
}

impl View {
    pub fn new(state: &str) -> Self {
        Self {
            state: state.to_owned(),
            attributes: Attributes::new(),
        }
    }

    pub fn with(mut self, name: &str, value: impl Into<Value>) -> Self {
        self.attributes.insert(name.to_owned(), value.into());
        self
    }

    /// The same if there is something to say.
    pub fn with_some(self, name: &str, value: Option<impl Into<Value>>) -> Self {
        match value {
            Some(value) => self.with(name, value),
            None => self,
        }
    }
}
