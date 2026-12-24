// SPDX-License-Identifier: Apache-2.0
//! One function of a device in the words of the home, whatever generation the
//! device is of.

use crate::value::{Fields, at, byte, plain, text, thousandth, whole};
use crate::words::Words;
use crate::{gen1, gen2};
use cave_home_hub::color;
use cave_home_hub::feature::{climate, cover, fan, light};
use cave_home_hub::{Attributes, DeviceInfo};
use serde_json::{Value, json};

/// The name of this device family in the home.
pub const PLATFORM: &str = "shelly";

/// What the home calls the address by which a gateway knows a valve
/// (`CONNECTION_BLUETOOTH`, `helpers/device_registry.py`).
pub const BLUETOOTH: &str = "bluetooth";

pub const BINARY_SENSOR: &str = "binary_sensor";
pub const BUTTON: &str = "button";
pub const CLIMATE: &str = "climate";
pub const COVER: &str = "cover";
pub const EVENT: &str = "event";
pub const FAN: &str = "fan";
pub const LIGHT: &str = "light";
pub const NUMBER: &str = "number";
pub const SELECT: &str = "select";
pub const SENSOR: &str = "sensor";
pub const SWITCH: &str = "switch";
pub const TEXT: &str = "text";
pub const UPDATE: &str = "update";

pub const UNKNOWN: &str = "unknown";

/// What becomes an entity of the home.
#[derive(Debug, Clone, PartialEq)]
pub struct Thing {
    pub domain: &'static str,
    pub unique_id: String,
    pub name: String,
    pub device: DeviceInfo,
    pub reading: Reading,
    pub attributes: Attributes,
    /// Where a wish for it goes, `None` for what only tells something.
    pub target: Option<Target>,
}

/// How a thing is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reading {
    /// The device is there and this part of it is not.
    Away,
    Is(String),
    /// It is a button: its state is when it was pressed last, which the device
    /// does not know.
    Pressed,
}

impl Reading {
    /// The state `text`, or `unknown` if the device does not know it.
    pub fn of(text: Option<String>) -> Self {
        Self::Is(text.unwrap_or_else(|| UNKNOWN.to_owned()))
    }

    pub fn on_off(is_on: Option<bool>) -> Self {
        Self::of(is_on.map(|is_on| if is_on { "on" } else { "off" }.to_owned()))
    }
}

/// Where a wish goes.
#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Gen1(gen1::Target),
    Gen2(gen2::Target),
}

/// What a sensor measures: the name of it, its class, its unit, and whether it
/// adds up (`components/sensor/const.py`, release 2026.12.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Measure {
    pub name: Words,
    pub class: Option<&'static str>,
    pub unit: Option<&'static str>,
    pub state_class: Option<&'static str>,
    /// The device counts in watt hours, the home in kilowatt hours.
    is_energy: bool,
}

impl Measure {
    /// Something that goes up and down.
    pub const fn now(name: Words, class: &'static str, unit: &'static str) -> Self {
        Self {
            name,
            class: Some(class),
            unit: Some(unit),
            state_class: Some("measurement"),
            is_energy: false,
        }
    }

    /// Something of no class.
    pub const fn plain(name: Words, unit: Option<&'static str>) -> Self {
        Self {
            name,
            class: None,
            unit,
            state_class: Some("measurement"),
            is_energy: false,
        }
    }

    const fn energy(name: Words) -> Self {
        Self {
            state_class: Some("total_increasing"),
            is_energy: true,
            ..Self::now(name, "energy", "kWh")
        }
    }

    /// The same, called `name`.
    pub const fn called(self, name: Words) -> Self {
        Self { name, ..self }
    }

    /// The same for something that goes up or down for another reason:
    /// `total`, or `None` for what no statistics are made of.
    pub const fn counted(self, state_class: Option<&'static str>) -> Self {
        Self {
            state_class,
            ..self
        }
    }

    pub fn state(&self, value: Option<&Value>) -> Reading {
        let value = value.filter(|value| !value.is_null());
        Reading::of(if self.is_energy {
            value.and_then(Value::as_f64).map(thousandth)
        } else {
            value.and_then(plain)
        })
    }

    pub fn attributes(&self) -> Attributes {
        let mut shown = Attributes::new();
        for (name, value) in [
            ("device_class", self.class),
            ("unit_of_measurement", self.unit),
            ("state_class", self.state_class),
        ] {
            if let Some(value) = value {
                shown.insert(name.to_owned(), json!(value));
            }
        }
        shown
    }
}

/// What several kinds of devices measure.
pub mod measure {
    use super::Measure;
    use crate::words;

    pub const APPARENT_POWER: Measure = Measure::now(words::APPARENT_POWER, "apparent_power", "VA");
    pub const BATTERY: Measure = Measure::now(words::BATTERY, "battery", "%");
    pub const CURRENT: Measure = Measure::now(words::CURRENT, "current", "A");
    pub const ENERGY: Measure = Measure::energy(words::ENERGY);
    pub const HUMIDITY: Measure = Measure::now(words::HUMIDITY, "humidity", "%");
    pub const ILLUMINANCE: Measure = Measure::now(words::ILLUMINANCE, "illuminance", "lx");
    pub const POWER: Measure = Measure::now(words::POWER, "power", "W");
    pub const POWER_FACTOR: Measure = Measure {
        unit: None,
        ..Measure::now(words::POWER_FACTOR, "power_factor", "")
    };
    pub const TEMPERATURE: Measure = Measure::now(words::TEMPERATURE, "temperature", "°C");
    pub const VOLTAGE: Measure = Measure::now(words::VOLTAGE, "voltage", "V");
}

/// The names and values of `value`, which is an object.
pub fn attributes(value: Value) -> Attributes {
    match value {
        Value::Object(fields) => fields.into_iter().collect(),
        _ => Attributes::new(),
    }
}

/// How a light shines, in the form of Home Assistant.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Shine {
    pub is_on: bool,
    /// The colour modes it can be in, in the order of the alphabet.
    pub modes: Vec<&'static str>,
    /// The one it is in.
    pub mode: &'static str,
    pub features: u32,
    /// From 0 to 255.
    pub brightness: Option<i64>,
    pub kelvin: Option<u32>,
    /// The warmest and the coldest white it has.
    pub whites: Option<(u32, u32)>,
    pub rgb: Option<(u8, u8, u8)>,
    pub white: Option<u8>,
    pub effects: Option<Vec<String>>,
    pub effect: Option<String>,
}

impl Shine {
    /// What Home Assistant shows of it (`LightEntity.state_attributes`,
    /// `components/light/__init__.py`, release 2026.12.3). How it shines is
    /// `null` while it is off.
    pub fn attributes(&self) -> Attributes {
        let mode = self.is_on.then_some(self.mode);
        let mut shown = Attributes::new();
        let mut has = |name: &str, value: Value| shown.insert(name.to_owned(), value);
        has("supported_color_modes", json!(self.modes));
        has("supported_features", json!(self.features));
        has("color_mode", json!(mode));
        if self.modes != ["onoff"] {
            has("brightness", json!(self.brightness.filter(|_| self.is_on)));
        }
        if let Some(effects) = &self.effects {
            has("effect_list", json!(effects));
            has("effect", json!(self.effect.as_ref().filter(|_| self.is_on)));
        }
        if let Some((warmest, coldest)) = self.whites {
            has("min_color_temp_kelvin", json!(warmest));
            has("max_color_temp_kelvin", json!(coldest));
            let kelvin = self.kelvin.filter(|_| mode == Some("color_temp"));
            has("color_temp_kelvin", json!(kelvin));
        }
        if self.modes == ["onoff"] || self.modes == ["brightness"] {
            return shown;
        }
        let rgbw = self.rgb.zip(self.white).map(|((r, g, b), w)| (r, g, b, w));
        // Its forms, each worked out as there (`_light_internal_convert_color`).
        let of_rgb = |(r, g, b)| {
            (
                color::rgb_to_hs(r, g, b),
                (r, g, b),
                color::rgb_to_xy(r, g, b),
            )
        };
        let forms = match mode {
            Some("rgb") => self.rgb.map(of_rgb),
            Some("rgbw") => rgbw.map(|(r, g, b, w)| of_rgb(color::rgbw_to_rgb(r, g, b, w))),
            Some("color_temp") => self.kelvin.map(|kelvin| {
                let (h, s) = color::kelvin_to_hs(kelvin);
                ((h, s), color::hs_to_rgb(h, s), color::hs_to_xy(h, s))
            }),
            _ => None,
        };
        has("hs_color", json!(forms.map(|(hs, ..)| hs)));
        has("rgb_color", json!(forms.map(|(_, rgb, _)| rgb)));
        has("xy_color", json!(forms.map(|(.., xy)| xy)));
        if self.modes.contains(&"rgbw") {
            has("rgbw_color", json!(rgbw.filter(|_| mode == Some("rgbw"))));
        }
        shown
    }
}

/// Red, green and blue in the list at `path`.
pub fn three(value: &Value, path: &[&str]) -> Option<(u8, u8, u8)> {
    let list = at(value, path)?.as_array()?;
    match list.as_slice() {
        [r, g, b] => Some((byte(r.as_f64()?), byte(g.as_f64()?), byte(b.as_f64()?))),
        _ => None,
    }
}

/// The brightness from 0 to 255 for a device that counts in percent
/// (`percentage_to_brightness`, `components/shelly/utils.py`).
pub fn from_percent(percent: f64) -> i64 {
    whole(255.0 * percent / 100.0)
}

/// And back (`brightness_to_percentage`). The darkest there is, is 1 and not
/// 0, which would be off.
pub fn percent(brightness: u8) -> u8 {
    u8::try_from(100 * (u32::from(brightness) + 1) / 255)
        .unwrap_or(100)
        .clamp(1, 100)
}

/// What every blind can do, and what those can do that know where they are, or
/// that have slats.
pub const COVER_BASE: u32 = cover::OPEN | cover::CLOSE | cover::STOP;
pub const COVER_POSITION: u32 = cover::SET_POSITION;
pub const COVER_TILT: u32 =
    cover::OPEN_TILT | cover::CLOSE_TILT | cover::STOP_TILT | cover::SET_TILT_POSITION;
pub use light::{EFFECT, TRANSITION};

/// What the fans can do that there are.
pub const FAN_ALL: u32 = fan::SET_SPEED | fan::PRESET_MODE | fan::TURN_OFF | fan::TURN_ON;

/// How a blind is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Blind {
    pub state: &'static str,
    pub features: u32,
    pub position: Option<i64>,
    pub tilt: Option<i64>,
    /// It does not know how far it is open, only where it went last.
    pub is_assumed: bool,
}

impl Blind {
    pub fn attributes(&self) -> Attributes {
        let is_closed = (self.state != UNKNOWN).then_some(self.state == "closed");
        let mut shown = attributes(json!({
            "device_class": "shutter",
            "supported_features": self.features,
            "is_closed": is_closed,
        }));
        if self.is_assumed {
            shown.insert("assumed_state".to_owned(), json!(true));
        }
        if self.features & COVER_TILT != 0 {
            shown.insert("closed_tilt_positions".to_owned(), json!([0]));
            shown.insert("open_tilt_position".to_owned(), json!(100));
        }
        for (name, value) in [
            ("current_position", self.position),
            ("current_tilt_position", self.tilt),
        ] {
            if let Some(value) = value {
                shown.insert(name.to_owned(), json!(value));
            }
        }
        shown
    }
}

/// An update of the software of a device (`components/update/__init__.py`).
/// The household installs it with the app of the device.
pub fn update(installed: Option<&str>, latest: Option<&str>) -> (Reading, Attributes) {
    let latest = latest.or(installed);
    let is_there = installed.zip(latest).map(|(old, new)| is_newer(new, old));
    let shown = json!({
        "device_class": "firmware",
        "supported_features": 0,
        "installed_version": installed,
        "latest_version": latest,
        "in_progress": false,
    });
    (Reading::on_off(is_there), attributes(shown))
}

/// Whether the version `new` comes after `old`. Without a number in both, they
/// are only told apart.
fn is_newer(new: &str, old: &str) -> bool {
    match (version(new), version(old)) {
        (Some(new), Some(old)) => new > old,
        _ => new != old,
    }
}

/// The first three numbers with points between them in `text`: `1.14.0` in
/// `20230913-112003/v1.14.0-gcb84623`.
pub fn version(text: &str) -> Option<[u32; 3]> {
    let is_part = |c: char| c.is_ascii_digit() || c == '.';
    text.split(|c| !is_part(c)).find_map(|word| {
        let mut parts = word.split('.').map(|part| part.parse().ok());
        let found = [parts.next()??, parts.next()??, parts.next()??];
        parts.next().is_none().then_some(found)
    })
}

/// The name in the settings of a part, if somebody has given it one.
pub fn own_name(settings: &Value) -> Option<&str> {
    text(settings, &["name"])
}

/// `target_t`, `min` and `max` of a thermostat and what else a home shows of it
/// (`components/climate/__init__.py`).
#[derive(Debug, Clone, PartialEq)]
pub struct Warmth {
    pub modes: Vec<&'static str>,
    pub range: (f64, f64),
    pub step: f64,
    pub features: u32,
    pub now: Option<f64>,
    pub target: Option<f64>,
    pub humidity: Option<f64>,
    pub action: &'static str,
    /// The names of the programmes it has, and the one it follows.
    pub presets: Option<(Vec<String>, Option<String>)>,
}

pub use climate::{
    PRESET_MODE as CLIMATE_PRESET, TARGET_TEMPERATURE as CLIMATE_TARGET, TURN_OFF as CLIMATE_OFF,
    TURN_ON as CLIMATE_ON,
};

impl Warmth {
    pub fn attributes(&self) -> Attributes {
        let mut shown = attributes(json!({
            "hvac_modes": self.modes,
            "temperature_unit": "°C",
            "min_temp": whole(self.range.0),
            "max_temp": whole(self.range.1),
            "target_temp_step": self.step,
            "supported_features": self.features,
            "current_temperature": self.now,
            "temperature": self.target,
            "hvac_action": self.action,
        }));
        if let Some(humidity) = self.humidity {
            shown.insert("current_humidity".to_owned(), json!(humidity));
        }
        if let Some((names, name)) = &self.presets {
            shown.insert("preset_modes".to_owned(), json!(names));
            shown.insert("preset_mode".to_owned(), json!(name));
        }
        shown
    }
}

/// The MAC address as it is written with colons: that of a connection.
pub fn with_colons(mac: &str) -> String {
    let digits: Vec<char> = mac.to_lowercase().chars().collect();
    let pairs = digits.chunks(2).map(|pair| pair.iter().collect::<String>());
    pairs.collect::<Vec<_>>().join(":")
}

/// `text` if it is a MAC address without colons, in capital letters.
pub fn mac(text: &str) -> Option<String> {
    let is_one = text.len() == 12 && text.bytes().all(|byte| byte.is_ascii_hexdigit());
    is_one.then(|| text.to_ascii_uppercase())
}

/// Fields out of what `json!` makes.
pub fn fields(value: Value) -> Fields {
    match value {
        Value::Object(fields) => fields,
        _ => Fields::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_version_is_newer_or_it_is_not() {
        for (new, old, state) in [
            ("1.5.0", "1.4.4", "on"),
            ("1.10.0", "1.9.9", "on"),
            ("1.4.4", "1.5.0", "off"),
            (
                "20230913-112003/v1.14.0-gcb84623",
                "20210323-104359/v1.10.1-gf276b51",
                "on",
            ),
            ("something", "else", "on"),
        ] {
            assert_eq!(
                update(Some(old), Some(new)).0,
                Reading::Is(state.to_owned())
            );
        }
        assert_eq!(update(Some("1.4.4"), None).0, Reading::Is("off".to_owned()));
        assert_eq!(update(None, None).0, Reading::Is("unknown".to_owned()));
        assert_eq!(
            version("20230913-112003/v1.14.0-gcb84623"),
            Some([1, 14, 0])
        );
        assert_eq!(version("1.2"), None);
    }

    #[test]
    fn brightness_is_percent_at_the_device() {
        // `utils.py` of the integration gives these, but for the 1.
        let percents = [1, 2, 26, 128, 254, 255].map(percent);
        assert_eq!(percents, [1, 1, 10, 50, 100, 100]);
        let brightness = [0.0, 1.0, 50.0, 100.0].map(from_percent);
        assert_eq!(brightness, [0, 3, 128, 255]);
    }

    #[test]
    fn a_mac_address_is_one() {
        assert_eq!(mac("00005e005301").as_deref(), Some("00005E005301"));
        assert_eq!(mac("00005e0053"), None);
        assert_eq!(mac("00005e00530x"), None);
        assert_eq!(with_colons("00005E005301"), "00:00:5e:00:53:01");
    }
}
