// SPDX-License-Identifier: Apache-2.0
//! What a device can call the kind of thing it is, and the units that go with
//! it.
//!
//! The names and the units are those of Home Assistant
//! (Apache-2.0): `const.py` and `__init__.py` of the components
//! `binary_sensor`, `button`, `cover`, `event`, `humidifier`, `number`,
//! `sensor`, `switch`, `update` and `valve`, and `strings.json` for the names that are shown.

/// The classes of a switch.
pub const SWITCH: [&str; 2] = ["outlet", "switch"];

/// The classes of a cover.
pub const COVER: [&str; 10] = [
    "awning", "blind", "curtain", "damper", "door", "garage", "gate", "shade", "shutter", "window",
];

/// The classes of a valve.
pub const VALVE: [&str; 2] = ["gas", "water"];

/// The classes of a humidifier.
pub const HUMIDIFIER: [&str; 2] = ["dehumidifier", "humidifier"];

/// The classes of an update.
pub const UPDATE: [&str; 1] = ["firmware"];

/// The classes of a button.
pub const BUTTON: [&str; 3] = ["identify", "restart", "update"];

/// The classes of an event.
pub const EVENT: [&str; 3] = ["button", "doorbell", "motion"];

/// The classes of a binary sensor.
pub const BINARY_SENSOR: [&str; 29] = [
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

/// The classes of a sensor.
pub const SENSOR: [&str; 62] = [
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

/// The classes of a sensor whose values are no numbers. A `number` has all
/// classes of a sensor but these.
pub const NOT_NUMBERS: [&str; 4] = ["date", "enum", "timestamp", "uptime"];

/// What the numbers of a sensor stand for.
pub const STATE_CLASSES: [&str; 4] = [
    "measurement",
    "measurement_angle",
    "total",
    "total_increasing",
];

/// The unit of an angle, the only one its class of states has.
pub const ANGLE: &str = "°";

/// The units a class of sensors has. A class that is not here has any.
pub fn units(class: &str) -> Option<&'static [Option<&'static str>]> {
    let entry = UNITS.iter().find(|(classes, _)| classes.contains(&class))?;
    Some(entry.1)
}

/// `None` stands for no unit at all.
const UNITS: &[(&[&str], &[Option<&str>])] = &[
    (&["absolute_humidity"], &[Some("g/m³"), Some("mg/m³")]),
    (&["apparent_power"], &[Some("VA"), Some("kVA"), Some("mVA")]),
    (&["aqi", "ph"], &[None]),
    (
        &["area"],
        &[
            Some("ac"),
            Some("cm²"),
            Some("ft²"),
            Some("ha"),
            Some("in²"),
            Some("km²"),
            Some("mi²"),
            Some("mm²"),
            Some("m²"),
            Some("yd²"),
        ],
    ),
    (
        &["atmospheric_pressure", "pressure"],
        &[
            Some("Pa"),
            Some("atm"),
            Some("bar"),
            Some("cbar"),
            Some("hPa"),
            Some("inHg"),
            Some("inH₂O"),
            Some("kPa"),
            Some("mPa"),
            Some("mbar"),
            Some("mmHg"),
            Some("psi"),
        ],
    ),
    (&["battery", "humidity", "moisture"], &[Some("%")]),
    (
        &["blood_glucose_concentration"],
        &[Some("mg/dL"), Some("mmol/L")],
    ),
    (&["carbon_dioxide"], &[Some("ppm")]),
    (
        &["carbon_monoxide"],
        &[Some("mg/m³"), Some("ppb"), Some("ppm"), Some("μg/m³")],
    ),
    (
        &["conductivity"],
        &[Some("S/cm"), Some("mS/cm"), Some("μS/cm")],
    ),
    (&["current"], &[Some("A"), Some("mA"), Some("μA")]),
    (
        &["data_rate"],
        &[
            Some("B/s"),
            Some("GB/s"),
            Some("Gbit/s"),
            Some("GiB/s"),
            Some("KiB/s"),
            Some("MB/s"),
            Some("Mbit/s"),
            Some("MiB/s"),
            Some("bit/s"),
            Some("kB/s"),
            Some("kbit/s"),
        ],
    ),
    (
        &["data_size"],
        &[
            Some("B"),
            Some("EB"),
            Some("EiB"),
            Some("GB"),
            Some("Gbit"),
            Some("GiB"),
            Some("KiB"),
            Some("MB"),
            Some("Mbit"),
            Some("MiB"),
            Some("PB"),
            Some("PiB"),
            Some("TB"),
            Some("TiB"),
            Some("YB"),
            Some("YiB"),
            Some("ZB"),
            Some("ZiB"),
            Some("bit"),
            Some("kB"),
            Some("kbit"),
        ],
    ),
    (
        &["distance"],
        &[
            Some("cm"),
            Some("ft"),
            Some("in"),
            Some("km"),
            Some("m"),
            Some("mi"),
            Some("mm"),
            Some("nmi"),
            Some("yd"),
        ],
    ),
    (
        &["duration"],
        &[
            Some("d"),
            Some("h"),
            Some("min"),
            Some("ms"),
            Some("s"),
            Some("μs"),
        ],
    ),
    (
        &["energy", "energy_storage"],
        &[
            Some("GJ"),
            Some("GWh"),
            Some("Gcal"),
            Some("J"),
            Some("MJ"),
            Some("MWh"),
            Some("Mcal"),
            Some("TWh"),
            Some("Wh"),
            Some("cal"),
            Some("kJ"),
            Some("kWh"),
            Some("kcal"),
            Some("mWh"),
            Some("thm"),
        ],
    ),
    (
        &["energy_distance"],
        &[
            Some("Wh/km"),
            Some("kWh/100km"),
            Some("km/kWh"),
            Some("mi/kWh"),
        ],
    ),
    (
        &["frequency"],
        &[
            Some("GHz"),
            Some("Hz"),
            Some("MHz"),
            Some("kHz"),
            Some("mHz"),
        ],
    ),
    (
        &["gas"],
        &[Some("CCF"), Some("L"), Some("MCF"), Some("ft³"), Some("m³")],
    ),
    (&["illuminance"], &[Some("lx")]),
    (&["irradiance"], &[Some("BTU/(h⋅ft²)"), Some("W/m²")]),
    (
        &["nitrogen_dioxide", "ozone"],
        &[Some("ppb"), Some("ppm"), Some("μg/m³")],
    ),
    (
        &["nitrogen_monoxide", "sulphur_dioxide"],
        &[Some("ppb"), Some("μg/m³")],
    ),
    (
        &["nitrous_oxide", "pm1", "pm10", "pm25", "pm4"],
        &[Some("μg/m³")],
    ),
    (
        &["power"],
        &[
            Some("GW"),
            Some("MW"),
            Some("TW"),
            Some("W"),
            Some("kW"),
            Some("mW"),
        ],
    ),
    (&["power_factor"], &[Some("%"), None]),
    (&["precipitation"], &[Some("cm"), Some("in"), Some("mm")]),
    (
        &["precipitation_intensity"],
        &[Some("in/d"), Some("in/h"), Some("mm/d"), Some("mm/h")],
    ),
    (&["radon"], &[Some("Bq/m³"), Some("pCi/L")]),
    (&["reactive_energy"], &[Some("kvarh"), Some("varh")]),
    (
        &["reactive_power"],
        &[Some("kvar"), Some("mvar"), Some("var")],
    ),
    (&["signal_strength"], &[Some("dB"), Some("dBm")]),
    (&["sound_pressure"], &[Some("dB"), Some("dBA")]),
    (
        &["speed"],
        &[
            Some("Beaufort"),
            Some("ft/s"),
            Some("in/d"),
            Some("in/h"),
            Some("in/s"),
            Some("km/h"),
            Some("kn"),
            Some("m/min"),
            Some("m/s"),
            Some("mm/d"),
            Some("mm/h"),
            Some("mm/s"),
            Some("mph"),
        ],
    ),
    (
        &["temperature", "temperature_delta"],
        &[Some("K"), Some("°C"), Some("°F")],
    ),
    (
        &["volatile_organic_compounds"],
        &[Some("mg/m³"), Some("μg/m³")],
    ),
    (
        &["volatile_organic_compounds_parts"],
        &[Some("ppb"), Some("ppm")],
    ),
    (
        &["voltage"],
        &[Some("MV"), Some("V"), Some("kV"), Some("mV"), Some("μV")],
    ),
    (
        &["volume", "volume_storage"],
        &[
            Some("CCF"),
            Some("L"),
            Some("MCF"),
            Some("fl. oz."),
            Some("ft³"),
            Some("gal"),
            Some("mL"),
            Some("m³"),
        ],
    ),
    (
        &["volume_flow_rate"],
        &[
            Some("L/h"),
            Some("L/min"),
            Some("L/s"),
            Some("ft³/min"),
            Some("gal/d"),
            Some("gal/h"),
            Some("gal/min"),
            Some("mL/s"),
            Some("m³/h"),
            Some("m³/min"),
            Some("m³/s"),
        ],
    ),
    (
        &["water"],
        &[
            Some("CCF"),
            Some("L"),
            Some("MCF"),
            Some("ft³"),
            Some("gal"),
            Some("m³"),
        ],
    ),
    (
        &["weight"],
        &[
            Some("g"),
            Some("kg"),
            Some("lb"),
            Some("mg"),
            Some("oz"),
            Some("st"),
            Some("μg"),
        ],
    ),
    (&["wind_direction"], &[Some("°")]),
    (
        &["wind_speed"],
        &[
            Some("Beaufort"),
            Some("ft/s"),
            Some("in/s"),
            Some("km/h"),
            Some("kn"),
            Some("m/min"),
            Some("m/s"),
            Some("mm/s"),
            Some("mph"),
        ],
    ),
];

/// The unit `unit` with the letters Home Assistant has for it.
pub fn unit(unit: &str) -> &str {
    let known = SAME_UNITS.iter().find(|(other, _)| *other == unit);
    known.map_or(unit, |(_, unit)| *unit)
}

/// Two ways to write one unit: the micro sign and the letter mu, for example,
/// look the same.
const SAME_UNITS: [(&str, &str); 13] = [
    ("\u{b5}Sv/h", "\u{3bc}Sv/h"),
    ("\u{b5}S/cm", "\u{3bc}S/cm"),
    ("\u{b5}V", "\u{3bc}V"),
    ("\u{b5}g/ft³", "\u{3bc}g/ft³"),
    ("\u{b5}g/m³", "\u{3bc}g/m³"),
    ("\u{b5}mol/s⋅m²", "\u{3bc}mol/s⋅m²"),
    ("\u{b5}g", "\u{3bc}g"),
    ("\u{b5}s", "\u{3bc}s"),
    ("mVAr", "mvar"),
    ("VAr", "var"),
    ("kVAr", "kvar"),
    ("VArh", "varh"),
    ("kVArh", "kvarh"),
];

/// What a thing without a name of its own is called: by its class.
pub fn title(class: &str) -> String {
    let known = TITLES.iter().find(|(name, _)| *name == class);
    known.map_or_else(
        || {
            let words = class.replace('_', " ");
            let mut letters = words.chars();
            letters
                .next()
                .map(|first| first.to_uppercase().chain(letters).collect())
                .unwrap_or_default()
        },
        |(_, title)| (*title).to_owned(),
    )
}

/// The classes whose title is not their name.
const TITLES: [(&str, &str); 11] = [
    ("aqi", "Air quality index"),
    ("battery_charging", "Charging"),
    ("energy_distance", "Energy per distance"),
    ("energy_storage", "Stored energy"),
    ("monetary", "Monetary balance"),
    ("ph", "pH"),
    ("pm1", "PM1"),
    ("pm10", "PM10"),
    ("pm25", "PM2.5"),
    ("pm4", "PM4"),
    ("volume_storage", "Stored volume"),
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_class_has_a_title_and_its_units() {
        assert_eq!(title("carbon_monoxide"), "Carbon monoxide");
        assert_eq!(title("pm25"), "PM2.5");
        assert_eq!(units("humidity"), Some(&[Some("%")][..]));
        assert_eq!(units("aqi"), Some(&[None][..]));
        assert_eq!(units("monetary"), None);
        assert_eq!(unit("\u{b5}g/m³"), "\u{3bc}g/m³");
        assert_eq!(unit("W"), "W");
    }

    #[test]
    fn every_class_with_units_is_one_of_a_sensor() {
        let with_units = UNITS.iter().flat_map(|(classes, _)| *classes);
        assert!(with_units.clone().all(|class| SENSOR.contains(class)));
        assert_eq!(with_units.count(), 57);
        assert!(NOT_NUMBERS.iter().all(|class| SENSOR.contains(class)));
    }
}
