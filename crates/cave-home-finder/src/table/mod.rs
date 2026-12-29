// SPDX-License-Identifier: Apache-2.0
// Portions of Home Assistant (Apache-2.0): copyright the authors of Home Assistant
//! What a device is: the one place that leads from a service, a description
//! or a USB id to a kind of device, its name, its model and its ids.
//!
//! By what each one is known is taken from Home Assistant (Apache-2.0), in the
//! version that `parity.manifest.toml` names:
//! `homeassistant/generated/{zeroconf,ssdp,usb}.py` and the `config_flow.py` of `airgradient`, `hue`, `wled`, `esphome`, `shelly`, `sonos`, `cast`,
//! `apple_tv`, `homekit_controller`, `unifi` and `zha`. For free@home it is
//! the integration of Adam Kingsley (MIT). The keys of Matter are in its core
//! specification, 4.3. What a robot vacuum says is in `NetworkAdvertisementManager`
//! of Valetudo (Apache-2.0).

mod usb;

use crate::kind::Kind;
use crate::knx;
use crate::mdns::{Announced, Wanted};
use crate::sighting::{Sighting, mac_of};
use crate::ssdp::Description;
use crate::text::{clean, hex};
use crate::unifi;
use std::net::{IpAddr, SocketAddr};
use std::time::Instant;

pub use usb::{Usb, by_usb};

/// Who reads what a device has announced.
enum Reader {
    /// It always says what the device is.
    All(fn(&Announced) -> Sighting),
    /// Some are of no interest, or do not say enough to be recognised again.
    Some(fn(&Announced) -> Option<Sighting>),
}

/// A service, what the name of a device there begins with (nothing: all are
/// of interest), and who reads it.
struct Row(&'static str, &'static [&'static str], Reader);

/// The services. The order has no meaning.
const SERVICES: [Row; 18] = [
    Row("_hue._tcp", &[], Reader::Some(hue)),
    Row("_wled._tcp", &[], Reader::All(wled)),
    Row("_esphomelib._tcp", &[], Reader::All(esphome)),
    Row("_shelly._tcp", &[], Reader::All(shelly)),
    Row("_solaredge-modbus._tcp", &[], Reader::All(solaredge)),
    Row("_airgradient._tcp", &[], Reader::All(airgradient)),
    Row("_valetudo._tcp", &[], Reader::Some(valetudo)),
    // Pages of all kinds are announced here, only some are of interest.
    Row(
        "_http._tcp",
        &["shelly", "tasmota", "free@home"],
        Reader::Some(page),
    ),
    Row("_matterc._udp", &[], Reader::Some(matter_to_add)),
    Row("_matter._tcp", &[], Reader::All(matter)),
    Row("_hap._tcp", &[], Reader::Some(homekit)),
    Row("_hap._udp", &[], Reader::Some(homekit)),
    Row("_sonos._tcp", &[], Reader::All(sonos)),
    Row("_googlecast._tcp", &[], Reader::Some(chromecast)),
    Row("_airplay._tcp", &[], Reader::All(airplay)),
    Row("_raop._tcp", &[], Reader::All(airplay)),
    Row("_ipp._tcp", &[], Reader::All(printer)),
    Row("_ipps._tcp", &[], Reader::All(printer)),
];

/// Where an adapter reaches a Hue bridge and a `UniFi` console.
const HTTPS: u16 = 443;

/// All services to look for.
pub fn services() -> Vec<Wanted> {
    SERVICES
        .iter()
        .map(|Row(service, names, _)| Wanted { service, names })
        .collect()
}

/// What has announced itself; none if it is of no interest, or does not say
/// enough to be recognised again.
pub fn by_service(announced: &Announced) -> Option<Sighting> {
    let Row(_, _, read) = SERVICES
        .iter()
        .find(|Row(service, _, _)| *service == announced.service)?;
    match read {
        Reader::All(read) => Some(read(announced)),
        Reader::Some(read) => read(announced),
    }
}

/// The sighting of a device that has announced itself: where it is, and that
/// this name is its own.
fn sighting(announced: &Announced, kind: Kind, unique_id: impl Into<String>) -> Sighting {
    let service = format!("{}.{}", announced.name, announced.service);
    let mut one = Sighting::new(kind, unique_id, announced.heard)
        .name(clean(&announced.name))
        .id("service", &service)
        .at(announced.addresses.clone())
        .detail("host", clean(&announced.host));
    one.trust = 2;
    // Matter devices, Hue bridges and others call their computer by its
    // hardware address, or by the longer one of a Thread radio.
    let first = announced.host.split('.').next().unwrap_or_default();
    one = one.mac(Some(first));
    match hex(first, 16) {
        Some(long) => one.id("eui", &long),
        None => one,
    }
}

fn hue(announced: &Announced) -> Option<Sighting> {
    let id = hex(&announced.txt.text("bridgeid")?, 16)?;
    let one = sighting(announced, Kind::HueBridge, id.clone());
    Some(hue_ids(one, &id).model(announced.txt.text("modelid")))
}

/// The id of a bridge is its hardware address with `fffe` in the middle.
fn hue_ids(one: Sighting, id: &str) -> Sighting {
    let one = one.id("hue", id);
    match (id.get(..6), id.get(6..10), id.get(10..)) {
        (Some(begin), Some("fffe"), Some(end)) => one.mac(Some(&format!("{begin}{end}"))),
        _ => one,
    }
}

/// The hardware address, or for want of one the name.
fn mac_or_name(announced: &Announced, mac: Option<String>) -> String {
    mac.unwrap_or_else(|| announced.name.to_lowercase())
}

fn wled(announced: &Announced) -> Sighting {
    let mac = announced.txt.text("mac").as_deref().and_then(mac_of);
    let id = mac_or_name(announced, mac.clone());
    sighting(announced, Kind::Wled, id).mac(mac.as_deref())
}

/// Its serial number is its hardware address.
fn airgradient(announced: &Announced) -> Sighting {
    let mac = announced.txt.text("serialno").as_deref().and_then(mac_of);
    let id = mac_or_name(announced, mac.clone());
    sighting(announced, Kind::AirMonitor, id)
        .model(announced.txt.text("model"))
        .mac(mac.as_deref())
        .detail("version", announced.txt.text("fw_ver"))
}

fn esphome(announced: &Announced) -> Sighting {
    let txt = &announced.txt;
    let mac = txt.text("mac").as_deref().and_then(mac_of);
    let id = mac_or_name(announced, mac.clone());
    let name = txt.text("friendly_name");
    let needs_key = txt.has("api_encryption").then(|| "yes".to_owned());
    sighting(announced, Kind::EspHome, id)
        .name(name.or_else(|| clean(&announced.name)))
        .model(txt.text("board"))
        .mac(mac.as_deref())
        .detail("needs_key", needs_key)
        .detail("version", txt.text("version"))
}

/// The name of a Shelly ends with its hardware address, or with a part of it.
fn shelly(announced: &Announced) -> Sighting {
    let end = announced.name.rsplit('-').next().unwrap_or_default();
    let mac = mac_of(end);
    let id = mac_or_name(announced, mac.clone());
    sighting(announced, Kind::Shelly, id)
        .model(announced.txt.text("app"))
        .mac(mac.as_deref())
        .detail("generation", announced.txt.text("gen"))
}

/// It does not say which one it is. That it is no wallbox shows when it is asked.
fn solaredge(announced: &Announced) -> Sighting {
    let unit = announced.txt.text("MODBUS_ID");
    let unit = unit.and_then(|unit| unit.parse().ok());
    // 1 is the usual one.
    let unit = unit.filter(|unit: &u8| (2..=247).contains(unit));
    sighting(
        announced,
        Kind::SolarInverter,
        announced.name.to_lowercase(),
    )
    .id("host", &announced.host)
    .detail("unit", unit.map(|unit| unit.to_string()))
}

fn valetudo(announced: &Announced) -> Option<Sighting> {
    let txt = &announced.txt;
    let id = txt.text("id")?.to_lowercase();
    let one = sighting(announced, Kind::RobotVacuum, id.clone())
        .id("valetudo", &id)
        .id("host", &announced.host)
        .name(txt.text("name").or_else(|| clean(&announced.name)))
        .model(txt.text("model"))
        .detail("version", txt.text("version"));
    Some(one)
}

fn page(announced: &Announced) -> Option<Sighting> {
    let name = announced.name.to_lowercase();
    if name.starts_with("shelly") {
        Some(shelly(announced))
    } else if name.starts_with("tasmota") {
        // Behind the name are the last digits of the hardware address, all that
        // the home has to know it again when it has signed in.
        let digits = name.split('-').nth(1).and_then(|part| hex(part, 6));
        let one = sighting(announced, Kind::Tasmota, name);
        Some(one.id("tasmota", digits.as_deref().unwrap_or_default()))
    } else if name.starts_with("free@home") {
        Some(sighting(announced, Kind::FreeAtHome, name))
    } else {
        None
    }
}

fn matter_to_add(announced: &Announced) -> Option<Sighting> {
    let txt = &announced.txt;
    // 0: nobody can add it at the moment.
    if txt.text("cm").is_none_or(|mode| mode == "0") {
        return None;
    }
    let mut one = sighting(announced, Kind::MatterToAdd, announced.name.to_lowercase());
    // Its own name is a number of chance.
    one.name = txt.text("dn");
    Some(
        one.id("host", &announced.host)
            .detail("discriminator", txt.text("d"))
            .detail("maker_and_product", txt.text("vp"))
            .detail("device_type", txt.text("dt")),
    )
}

fn matter(announced: &Announced) -> Sighting {
    let mut one = sighting(announced, Kind::Matter, announced.name.to_lowercase());
    one.name = None;
    // It is announced once for each home it belongs to.
    one.id("host", &announced.host)
}

fn homekit(announced: &Announced) -> Option<Sighting> {
    let txt = &announced.txt;
    let id = txt.text("id")?.to_lowercase();
    let flags: u8 = txt.text("sf").and_then(|flags| flags.parse().ok())?;
    let has_a_home = (flags & 1 == 0).then(|| "yes".to_owned());
    Some(
        sighting(announced, Kind::HomeKit, id.clone())
            .model(txt.text("md"))
            .id("homekit", &id)
            .detail("category", txt.text("ci"))
            .detail("has_a_home", has_a_home),
    )
}

/// `RINCON_`, the hardware address, and `01400`.
fn sonos_ids(one: Sighting, player: &str) -> Sighting {
    let mac = player.get(7..19);
    one.id("sonos", player).mac(mac)
}

fn sonos(announced: &Announced) -> Sighting {
    let (player, room) = announced
        .name
        .split_once('@')
        .unwrap_or((&announced.name, ""));
    let first = announced.host.split('.').next().unwrap_or_default();
    let mac = first.rsplit('-').next().and_then(mac_of);
    let one = sighting(announced, Kind::Sonos, player).mac(mac.as_deref());
    sonos_ids(one, player).name(clean(room))
}

fn chromecast(announced: &Announced) -> Option<Sighting> {
    let txt = &announced.txt;
    let model = txt.text("md");
    // A group of speakers is at the address of one of them.
    if model.as_deref() == Some("Google Cast Group") {
        return None;
    }
    let id = uuid(&hex(&txt.text("id")?, 32)?);
    Some(
        sighting(announced, Kind::Chromecast, id.clone())
            .id("uuid", &id)
            .name(txt.text("fn").or_else(|| clean(&announced.name)))
            .model(model),
    )
}

fn airplay(announced: &Announced) -> Sighting {
    let txt = &announced.txt;
    // One of the two services has the address in front of the name.
    let (mac, name) = match announced.name.split_once('@') {
        Some((mac, name)) if announced.service == "_raop._tcp" => (mac_of(mac), name),
        _ => {
            let mac = txt.text("deviceid").as_deref().and_then(mac_of);
            (mac, announced.name.as_str())
        }
    };
    let id = mac_or_name(announced, mac.clone());
    sighting(announced, Kind::AirPlay, id)
        .name(clean(name))
        .model(txt.text("model").or_else(|| txt.text("am")))
        .mac(mac.as_deref())
}

fn printer(announced: &Announced) -> Sighting {
    let txt = &announced.txt;
    let id = txt.text("uuid").map(|id| id.to_lowercase());
    let unique = id.clone().unwrap_or_else(|| announced.name.to_lowercase());
    sighting(announced, Kind::Printer, unique)
        .id("uuid", id.as_deref().unwrap_or_default())
        // It is announced once for each way to print.
        .id("printer", &announced.name)
        .model(txt.text("ty"))
        .detail("place", txt.text("note"))
}

/// The digits with the lines between them.
fn uuid(digits: &str) -> String {
    let parts = [0..8, 8..12, 12..16, 16..20, 20..32];
    let parts = parts.map(|part| digits.get(part).unwrap_or_default());
    parts.join("-")
}

/// What an answer over SSDP says, with the description it leads to.
#[derive(Debug)]
pub struct Described<'a> {
    pub uuid: &'a str,
    /// Where the description is.
    pub place: SocketAddr,
    pub description: Option<&'a Description>,
    /// Only Hue bridges put this into their answer.
    pub hue_bridge: Option<&'a str>,
    pub heard: Instant,
}

/// What has answered over SSDP; none if it is of no interest.
pub fn by_description(described: &Described<'_>) -> Option<Sighting> {
    let nothing = Description::default();
    let about = described.description.unwrap_or(&nothing);
    let kind = about.kind.as_deref().unwrap_or_default();
    let has = |text: &Option<String>, part: &str| {
        text.as_ref()
            .is_some_and(|text| text.to_lowercase().contains(part))
    };
    let serial = about.serial.as_deref();
    let at = |port| vec![SocketAddr::new(described.place.ip(), port)];
    let own = at(described.place.port());
    let new = |kind, unique_id: &str| {
        let mut one = Sighting::new(kind, unique_id, described.heard)
            .id("uuid", described.uuid)
            .name(about.name.clone())
            .model(about.model.clone())
            .at(own.clone());
        one.trust = 1;
        one
    };
    let is_hue = has(&about.model, "philips hue bridge") && !has(&about.maker_page, "dresden");
    if is_hue || described.hue_bridge.is_some() {
        let id = described.hue_bridge.and_then(|id| hex(id, 16));
        // Older bridges do not say their id; it is made of their address.
        let id = id.or_else(|| {
            let mac = mac_of(serial?)?;
            Some(format!("{}fffe{}", mac.get(..6)?, mac.get(6..)?))
        })?;
        let one = new(Kind::HueBridge, &id).model(about.model_number.clone());
        return Some(hue_ids(one, &id).mac(serial).at(at(HTTPS)));
    }
    if has(&about.maker, "ubiquiti") && has(&about.about_model, "unifi dream") {
        let id = serial.and_then(mac_of);
        let one = new(Kind::UnifiConsole, id.as_deref().unwrap_or(described.uuid));
        let model = about.about_model.clone();
        return Some(one.mac(serial).model(model).at(at(HTTPS)));
    }
    if kind.contains(":ZonePlayer:") {
        let player = about.udn.as_deref()?.trim_start_matches("uuid:");
        let name = about.room.clone().or_else(|| about.name.clone());
        return Some(sonos_ids(new(Kind::Sonos, player), player).name(name));
    }
    if kind.contains(":InternetGatewayDevice:") || kind.contains(":fritzbox:") {
        return Some(new(Kind::Router, described.uuid));
    }
    if kind.contains(":Printer:") {
        return Some(new(Kind::Printer, described.uuid));
    }
    None
}

/// A KNX gateway that has answered.
pub fn by_knx(gateway: &knx::Gateway, heard: Instant) -> Sighting {
    Sighting::new(Kind::KnxGateway, gateway.serial.clone(), heard)
        .id("knx", &gateway.serial)
        .mac(Some(&gateway.mac))
        .name(gateway.name.clone())
        .at(vec![gateway.place])
        .detail(
            "individual_address",
            Some(gateway.individual_address.clone()),
        )
}

/// A `UniFi` device that has answered; none if it does not say who it is.
pub fn by_unifi(reply: &unifi::Reply, from: IpAddr, heard: Instant) -> Option<Sighting> {
    let mac = reply.mac.as_deref()?;
    // It may answer from another network the next time, and has not moved then.
    let others = reply.addresses.iter().map(|ip| IpAddr::V4(*ip));
    let others = others.filter(|ip| *ip != from);
    let addresses = std::iter::once(from).chain(others);
    let addresses = addresses.map(|ip| SocketAddr::new(ip, HTTPS)).collect();
    let platform = reply.platform.as_deref().unwrap_or_default();
    let kind = if reply.is_console {
        Kind::UnifiConsole
    } else if platform.to_lowercase().contains("doorbell") {
        Kind::UnifiDoorbell
    } else if platform.starts_with("UVC") {
        Kind::UnifiCamera
    } else {
        Kind::UnifiNetwork
    };
    Some(
        Sighting::new(kind, mac, heard)
            .mac(Some(mac))
            .name(reply.name.clone())
            .model(reply.model.clone().or_else(|| reply.platform.clone()))
            .at(addresses),
    )
}

#[cfg(test)]
mod tests;
