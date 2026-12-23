// SPDX-License-Identifier: Apache-2.0
//! A device in the words of the home: its entities, their names, their states
//! and their attributes.
//!
//! The attributes of a light are those of Home Assistant
//! (`capability_attributes` and `state_attributes`,
//! `components/light/__init__.py`), as its integration for these devices fills
//! them in (`components/tasmota/light.py`), release 2026.5.2. A value that is
//! not known is `null` there and here, and so are all values of a light that
//! is off. `rgb_color`, `xy_color` and the color of a white, which Home
//! Assistant works out from the others, are not here.

use cave_home_hub::{Attributes, DeviceEntry, DeviceInfo, NewEntity, color};
use cave_home_tasmota::{Color, Device, Light, LightKind, MacAddress, Output};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// The name of this device family in the home.
pub const PLATFORM: &str = "tasmota";
/// What a light is.
pub const LIGHT: &str = "light";
/// What every other output is. Nothing is known about one but that it can be
/// on and off.
const SWITCH: &str = "switch";

/// Who made the software of the devices. It is the same for all of them; who
/// made the device is not said.
const MANUFACTURER: &str = "Tasmota";

/// How many characters of a name, a model or a version are kept. A page breaks
/// a name into lines however long it is, and with this one a tile is still a
/// tile among others. A device can send up to 698.
const LONGEST: usize = 64;

/// The temperatures a white light can have here, in mireds: 500 is the warmest
/// one, 153 the coldest.
const WARMEST: u16 = 500;
const COLDEST: u16 = 153;

/// `text` as one short line: without line breaks and other characters that
/// are no text, and cut to [`LONGEST`]. `None` if nothing is left.
pub fn one_line(text: &str) -> Option<String> {
    let text = text.replace(char::is_control, " ");
    let words: Vec<&str> = text.split_whitespace().collect();
    let line: String = words.join(" ").chars().take(LONGEST).collect();
    let line = line.trim_end();
    (!line.is_empty()).then(|| line.to_owned())
}

/// How the device with this address is told from all others: `00005E005301`.
fn identity(address: MacAddress) -> String {
    address.to_string().replace(':', "")
}

/// The identifier of the device with this address in the home.
pub fn identifier(address: MacAddress) -> (String, String) {
    (PLATFORM.to_owned(), identity(address))
}

/// Whether a device the home knows is one of this family.
pub fn is_ours(device: &DeviceEntry) -> bool {
    let mut identifiers = device.identifiers.iter();
    identifiers.any(|(platform, _)| platform == PLATFORM)
}

/// How one of its outputs is told from everything else of this family, for
/// ever: `00005E005301-1`.
fn unique_id(address: MacAddress, output: Output) -> String {
    format!("{}-{output}", identity(address))
}

/// Whether `unique_id` is that of an output of the device with this address.
pub fn belongs_to(unique_id: &str, address: MacAddress) -> bool {
    unique_id
        .rsplit_once('-')
        .is_some_and(|(device, _)| device == identity(address))
}

/// The entities of `device`, which has the address `address`: one for each
/// output.
pub fn entities(device: &Device, address: MacAddress) -> BTreeMap<Output, NewEntity> {
    let name = device
        .name()
        .and_then(one_line)
        // Only the topic tells it from others that have no name.
        .or_else(|| one_line(device.topic().as_str()));
    let info = DeviceInfo {
        identifiers: vec![identifier(address)],
        // In small letters, as Home Assistant has them (`format_mac`,
        // `helpers/device_registry.py`): another family may know the device
        // by the same address.
        connections: vec![("mac".to_owned(), address.to_string().to_ascii_lowercase())],
        manufacturer: Some(MANUFACTURER.to_owned()),
        name: name.clone(),
        model: device.model().and_then(one_line),
        sw_version: device.firmware().and_then(one_line),
        ..DeviceInfo::default()
    };
    let name = name.unwrap_or_default();
    let is_alone = device.outputs().nth(1).is_none();
    let light = device.light().map(|light| light.output);
    let entity = |output: Output| NewEntity {
        platform: PLATFORM.to_owned(),
        unique_id: unique_id(address, output),
        domain: if light == Some(output) { LIGHT } else { SWITCH }.to_owned(),
        name: match device.output_name(output).and_then(one_line) {
            Some(own) => own,
            None if is_alone => name.clone(),
            None => format!("{name} {output}"),
        },
        device: Some(info.clone()),
    };
    device
        .outputs()
        .map(|output| (output, entity(output)))
        .collect()
}

/// The attributes of a light of this `kind`, `None` for one that cannot be
/// dimmed. `light` is what it has said about its values.
pub fn attributes(kind: Option<LightKind>, light: Option<Light>, is_on: bool) -> Attributes {
    let Some(kind) = kind else {
        let mode = "onoff";
        return named([
            ("supported_color_modes", json!([mode])),
            ("color_mode", json!(is_on.then_some(mode))),
        ]);
    };
    let light = light.filter(|_| is_on);
    let mode = light.and_then(|light| color_mode(kind, light));
    let mut attributes = named([
        ("supported_color_modes", json!(color_modes(kind))),
        ("color_mode", json!(mode)),
        (
            "brightness",
            json!(light.and_then(|light| light.brightness).map(of_255)),
        ),
    ]);
    if kind.has_white_temperature() {
        let temperature = light
            .filter(|_| mode == Some("color_temp"))
            .and_then(|light| light.white_temperature);
        attributes.extend(named([
            ("min_color_temp_kelvin", json!(kelvin(WARMEST))),
            ("max_color_temp_kelvin", json!(kelvin(COLDEST))),
            ("color_temp_kelvin", json!(temperature.map(kelvin))),
        ]));
    }
    if kind.has_color() {
        let color = light.and_then(|light| light.color);
        let color = color.map(|color| [f64::from(color.hue), f64::from(color.saturation)]);
        attributes.extend(named([("hs_color", json!(color))]));
    }
    attributes
}

fn named<const N: usize>(attributes: [(&str, Value); N]) -> Attributes {
    attributes
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
}

/// What a light of this kind can be told to show, in the order of the
/// alphabet.
const fn color_modes(kind: LightKind) -> &'static [&'static str] {
    match kind {
        LightKind::Dimmable => &["brightness"],
        LightKind::Cct => &["color_temp"],
        LightKind::Rgb => &["hs"],
        LightKind::Rgbw => &["hs", "white"],
        LightKind::RgbCct => &["color_temp", "hs"],
    }
}

/// What a light of this kind shows, `None` if that is not known. One that has
/// white next to its colors shows either a color or white.
fn color_mode(kind: LightKind, light: Light) -> Option<&'static str> {
    let modes = color_modes(kind);
    if let [only] = modes {
        return Some(only);
    }
    let shows = |is_color: bool| {
        let mut modes = modes.iter().copied();
        modes.find(|mode| (*mode == "hs") == is_color)
    };
    if light.color.is_some() {
        shows(true)
    } else if light.kind.has_color() {
        // It has said its colors, and all of them are dark.
        shows(false)
    } else {
        None
    }
}

/// The color temperature in Kelvin for one in mireds
/// (`color_temperature_mired_to_kelvin`, `util/color.py`).
fn kelvin(mireds: u16) -> u32 {
    1_000_000 / u32::from(mireds)
}

/// The temperature in mireds for one in Kelvin, as warm or as cold as there is.
pub fn mireds(kelvin: u32) -> u16 {
    let mireds = u16::try_from(color::kelvin_to_mired(kelvin));
    mireds.unwrap_or(WARMEST).clamp(COLDEST, WARMEST)
}

/// The color for a hue from 0 to 360 and a saturation from 0 to 100. A device
/// takes whole numbers only.
pub fn on_the_wheel(hue: f64, saturation: f64) -> Color {
    let whole = |value: f64| format!("{value:.0}");
    Color {
        hue: whole(hue).parse().unwrap_or_default(),
        saturation: whole(saturation).parse().unwrap_or_default(),
    }
}

/// The brightness from 0 to 255 for one in percent, rounded as Python does it:
/// from the middle to the even neighbour.
fn of_255(percent: u8) -> u8 {
    let hundredths = u32::from(percent) * 255;
    let (whole, rest) = (hundredths / 100, hundredths % 100);
    let is_up = rest > 50 || (rest == 50 && whole % 2 == 1);
    u8::try_from(whole + u32::from(is_up)).unwrap_or(u8::MAX)
}

/// The brightness in percent for one from 1 to 255 (`scale_brightness`,
/// `components/tasmota/light.py`). It is never 0, which would switch the light
/// off.
///
/// There are fewer of these, so a light does not have every brightness there
/// is. The one it has said comes back as it went.
pub fn percent(brightness: u8) -> u8 {
    let percent = (u32::from(brightness) * 200 + 255) / 510;
    u8::try_from(percent.max(1)).unwrap_or(100)
}
