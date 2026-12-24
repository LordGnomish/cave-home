// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
//! Sticks, by what they say at the USB.

use crate::kind::Kind;
use crate::sighting::Sighting;
use std::path::PathBuf;
use std::time::Instant;

/// A serial port at the USB, with what its stick says about itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Usb {
    pub vendor: u16,
    pub product: u16,
    pub maker: Option<String>,
    pub name: Option<String>,
    pub serial: Option<String>,
    /// Which part of the stick it is, as in `00`.
    pub interface: Option<String>,
    pub interface_name: Option<String>,
    /// The path that stays the same, if the system has one.
    pub path: PathBuf,
}

/// Vendor and product, parts of the name in small letters in their order, and
/// what it is. The first row that fits counts.
struct Row(u16, &'static [u16], &'static [&'static str], Kind);

/// The makers of the chips. Their numbers are in sticks for everything, so the
/// name has to say what the stick is for.
const SILICON_LABS: u16 = 0x10c4;
const FTDI: u16 = 0x0403;
const WCH: u16 = 0x1a86;
const ESPRESSIF: u16 = 0x303a;

const STICKS: [Row; 20] = {
    use Kind::{ZWaveStick, ZigbeeOrThreadStick, ZigbeeStick};
    [
        Row(
            ESPRESSIF,
            &[0x4001, 0x831a],
            &["zbt-2"],
            ZigbeeOrThreadStick,
        ),
        Row(ESPRESSIF, &[0x4001], &["zwa-2"], ZWaveStick),
        Row(
            ESPRESSIF,
            &[0x4001],
            &["sonoff", "max", "cc2674p10"],
            ZigbeeStick,
        ),
        Row(
            SILICON_LABS,
            &[0xea60],
            &["skyconnect"],
            ZigbeeOrThreadStick,
        ),
        Row(
            SILICON_LABS,
            &[0xea60],
            &["connect zbt-1"],
            ZigbeeOrThreadStick,
        ),
        Row(SILICON_LABS, &[0x8a2a], &["z-wave"], ZWaveStick),
        Row(SILICON_LABS, &[0x8a2a], &["zigbee"], ZigbeeStick),
        Row(SILICON_LABS, &[0xea60], &["sonoff", "zwave"], ZWaveStick),
        Row(SILICON_LABS, &[0xea60], &["sonoff", "max"], ZigbeeStick),
        Row(
            SILICON_LABS,
            &[0xea60],
            &["sonoff", "lite", "mg21"],
            ZigbeeStick,
        ),
        Row(SILICON_LABS, &[0xea60], &["2652"], ZigbeeStick),
        Row(SILICON_LABS, &[0xea60], &["slzb-07"], ZigbeeStick),
        Row(SILICON_LABS, &[0x8b34], &["bv 2010/10"], ZigbeeStick),
        Row(WCH, &[0x55d4], &["sonoff", "plus"], ZigbeeStick),
        Row(SILICON_LABS, &[0xea60], &["sonoff", "plus"], ZigbeeStick),
        Row(WCH, &[0x7523], &["zigstar"], ZigbeeStick),
        Row(0x1cf1, &[0x0030], &["conbee"], ZigbeeStick),
        Row(FTDI, &[0x6015], &["conbee"], ZigbeeStick),
        Row(FTDI, &[0x6015], &["zigate"], ZigbeeStick),
        Row(0x0658, &[0x0200], &[], ZWaveStick),
    ]
};

/// Names that are clear whatever the chip is.
const NAMES: [(&str, Kind); 3] = [
    ("tubeszb", Kind::ZigbeeStick),
    ("zigate", Kind::ZigbeeStick),
    ("openthread", Kind::ThreadStick),
];

/// The radios that need another language than the one the hub speaks with a
/// stick (EZSP), by a part of the name. They are called as in `zha`.
const OTHER_RADIOS: [(&str, &str); 7] = [
    ("2652", "znp"),
    ("cc2674", "znp"),
    ("zigstar", "znp"),
    ("slzb-07p7", "znp"),
    ("slzb-07p10", "znp"),
    ("conbee", "deconz"),
    ("zigate", "zigate"),
];

/// The radio of a Zigbee stick with the name `text`, if the hub cannot talk to it.
fn other_radio(vendor: u16, text: &str) -> Option<&'static str> {
    // The one with a radio that the hub knows is called `V2`, and a newer one has the
    // radio in its name. The chip for the USB tells nothing: some with `V2` have that
    // of the older sort.
    let is_known = ["v2", "mg2"].iter().any(|part| text.contains(part));
    if vendor == SILICON_LABS && is_in(text, &["sonoff", "plus"]) && !is_known {
        return Some("znp");
    }
    let radio = OTHER_RADIOS.iter().find(|(part, _)| text.contains(part));
    radio.map(|(_, radio)| *radio)
}

/// What this port is.
pub fn by_usb(usb: &Usb) -> Sighting {
    let texts = [&usb.name, &usb.interface_name];
    let texts: Vec<&str> = texts.into_iter().flatten().map(String::as_str).collect();
    let text = texts.join(" ").to_lowercase();
    let kind = STICKS
        .iter()
        .find(|Row(vendor, products, parts, _)| {
            *vendor == usb.vendor && products.contains(&usb.product) && is_in(&text, parts)
        })
        .map(|Row(_, _, _, kind)| *kind)
        .or_else(|| {
            let named = NAMES.iter().find(|(part, _)| text.contains(part));
            named.map(|(_, kind)| *kind)
        })
        .unwrap_or(Kind::SerialStick);
    let is_for_zigbee = matches!(kind, Kind::ZigbeeStick | Kind::ZigbeeOrThreadStick);
    let radio = is_for_zigbee.then(|| other_radio(usb.vendor, &text));
    let mut id = format!("{:04x}:{:04x}", usb.vendor, usb.product);
    // Without a number of its own, a stick is known by the port it is in.
    let own = usb.serial.clone();
    let own = own.unwrap_or_else(|| usb.path.to_string_lossy().into_owned());
    for part in [Some(&own), usb.interface.as_ref()].into_iter().flatten() {
        id.push(':');
        id.push_str(part);
    }
    let mut one = Sighting::new(kind, id.clone(), Instant::now())
        .id("usb", &id)
        .name(usb.name.clone())
        .model(usb.name.clone())
        .detail("maker", usb.maker.clone())
        .detail("radio", radio.flatten().map(str::to_owned));
    one.path = Some(usb.path.clone());
    one
}

/// Whether the parts are in `text`, one behind the other.
fn is_in(text: &str, parts: &[&str]) -> bool {
    let mut rest = Some(text);
    for part in parts {
        rest = rest
            .and_then(|text| text.split_once(part))
            .map(|(_, behind)| behind);
    }
    rest.is_some()
}
