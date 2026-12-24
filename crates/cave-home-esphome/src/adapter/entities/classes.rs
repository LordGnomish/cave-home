// SPDX-License-Identifier: Apache-2.0
//! The device classes there are, for each domain. A device can send any text;
//! what is not in these lists is left out, as Home Assistant does it
//! (Apache-2.0, `const.py` and `__init__.py` of the components).

const SENSOR: &[&str] = &[
    "absolute_humidity",
    "apparent_power",
    "aqi",
    "area",
    "atmospheric_pressure",
    "battery",
    "blood_glucose_concentration",
    "carbon_dioxide",
    "carbon_monoxide",
    "conductivity",
    "current",
    "data_rate",
    "data_size",
    "date",
    "distance",
    "duration",
    "energy",
    "energy_distance",
    "energy_storage",
    "enum",
    "frequency",
    "gas",
    "humidity",
    "illuminance",
    "irradiance",
    "moisture",
    "monetary",
    "nitrogen_dioxide",
    "nitrogen_monoxide",
    "nitrous_oxide",
    "ozone",
    "ph",
    "pm1",
    "pm10",
    "pm25",
    "pm4",
    "power",
    "power_factor",
    "precipitation",
    "precipitation_intensity",
    "pressure",
    "radon",
    "reactive_energy",
    "reactive_power",
    "signal_strength",
    "sound_pressure",
    "speed",
    "sulphur_dioxide",
    "temperature",
    "temperature_delta",
    "timestamp",
    "uptime",
    "volatile_organic_compounds",
    "volatile_organic_compounds_parts",
    "voltage",
    "volume",
    "volume_flow_rate",
    "volume_storage",
    "water",
    "weight",
    "wind_direction",
    "wind_speed",
];

/// Those of a sensor that a number does not have.
const NOT_FOR_NUMBERS: &[&str] = &["date", "enum", "timestamp", "uptime"];

const BINARY_SENSOR: &[&str] = &[
    "battery",
    "battery_charging",
    "carbon_monoxide",
    "cold",
    "connectivity",
    "door",
    "garage_door",
    "gas",
    "glass_break",
    "heat",
    "light",
    "lock",
    "moisture",
    "motion",
    "moving",
    "occupancy",
    "opening",
    "plug",
    "power",
    "presence",
    "problem",
    "running",
    "safety",
    "smoke",
    "sound",
    "tamper",
    "update",
    "vibration",
    "window",
];

const COVER: &[&str] = &[
    "awning", "blind", "curtain", "damper", "door", "garage", "gate", "shade", "shutter", "window",
];

const SWITCH: &[&str] = &["outlet", "switch"];

const BUTTON: &[&str] = &["identify", "restart", "update"];

/// `class`, if there is such a class in `domain`.
pub fn known<'a>(domain: &str, class: &'a str) -> Option<&'a str> {
    let classes = match domain {
        "number" if NOT_FOR_NUMBERS.contains(&class) => return None,
        "number" | "sensor" => SENSOR,
        "binary_sensor" => BINARY_SENSOR,
        "cover" => COVER,
        "switch" => SWITCH,
        "button" => BUTTON,
        "event" => &["button", "doorbell", "motion"],
        "media_player" => &["speaker"],
        "update" => &["firmware"],
        "valve" => &["gas", "water"],
        _ => return None,
    };
    classes.contains(&class).then_some(class)
}

#[cfg(test)]
mod tests {
    use super::known;

    #[test]
    fn only_the_classes_of_a_domain_are_known() {
        assert_eq!(known("sensor", "temperature"), Some("temperature"));
        assert_eq!(known("sensor", "timestamp"), Some("timestamp"));
        assert_eq!(known("number", "temperature"), Some("temperature"));
        assert_eq!(known("binary_sensor", "motion"), Some("motion"));
        assert_eq!(known("cover", "garage"), Some("garage"));
        assert_eq!(known("sensor", "radon"), Some("radon"));
        assert_eq!(known("number", "radon"), Some("radon"));
        let glass = "glass_break";
        assert_eq!(known("binary_sensor", glass), Some(glass));
        assert_eq!(known("switch", "outlet"), Some("outlet"));
        assert_eq!(known("button", "restart"), Some("restart"));
        for (domain, class) in [
            ("sensor", "motion"),
            ("sensor", ""),
            ("sensor", "Temperature"),
            ("number", "timestamp"),
            ("cover", "temperature"),
            ("lock", "door"),
        ] {
            assert_eq!(known(domain, class), None, "{domain} {class}");
        }
    }
}
