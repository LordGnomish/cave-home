// SPDX-License-Identifier: Apache-2.0
//! Each device as it introduces itself. The names, numbers and addresses are
//! made up; the services and keys are those of the devices.

use super::*;
use crate::dns::Txt;
use crate::testing::at;
use std::net::SocketAddr;
use std::time::Instant;

/// A device that announces `service` as `name`, on the computer `host`.
fn announced(service: &'static str, name: &str, host: &str, port: u16, txt: &[&str]) -> Announced {
    let bytes: Vec<u8> = txt
        .iter()
        .flat_map(|entry| {
            let length = u8::try_from(entry.len()).unwrap_or(u8::MAX);
            std::iter::once(length).chain(entry.bytes())
        })
        .collect();
    Announced {
        service,
        name: name.to_owned(),
        host: host.to_owned(),
        port,
        txt: Txt::read(&bytes).unwrap_or_default(),
        addresses: vec![SocketAddr::new(at("192.0.2.9"), port)],
        link: 7,
        heard: Instant::now(),
    }
}

/// What it is, its name, model and unique id.
fn short(sighting: Option<&Sighting>) -> Option<(Kind, &str, &str, &str)> {
    let one = sighting?;
    let name = one.name.as_deref().unwrap_or("");
    let model = one.model.as_deref().unwrap_or("");
    Some((one.kind, name, model, one.unique_id.as_str()))
}

fn detail<'a>(sighting: Option<&'a Sighting>, key: &str) -> Option<&'a str> {
    sighting?.details.get(key).map(String::as_str)
}

fn has(sighting: Option<&Sighting>, id: &str) -> bool {
    sighting.is_some_and(|one| one.ids.contains(id))
}

#[test]
fn every_service_that_is_looked_for_is_in_the_table_once() {
    let services = services();
    for (at, one) in services.iter().enumerate() {
        assert!(one.service.starts_with('_'));
        assert!(one.service.ends_with("._tcp") || one.service.ends_with("._udp"));
        assert!(
            !services[at + 1..]
                .iter()
                .any(|other| other.service == one.service)
        );
        assert!(one.names.iter().all(|name| *name == name.to_lowercase()));
    }
    assert!(services.len() >= 14);
}

#[test]
fn a_hue_bridge() {
    let seen = announced(
        "_hue._tcp",
        "Philips Hue - AA0001",
        "02005eaa0001.local",
        443,
        &["bridgeid=02005EFFFEAA0001", "modelid=BSB002"],
    );
    let seen = by_service(&seen);
    let seen = seen.as_ref();
    assert_eq!(
        short(seen),
        Some((
            Kind::HueBridge,
            "Philips Hue - AA0001",
            "BSB002",
            "02005efffeaa0001"
        ))
    );
    assert!(has(seen, "hue:02005efffeaa0001"));
    assert!(
        has(seen, "mac:02005eaa0001"),
        "it is in the id of the bridge"
    );
    assert_eq!(
        seen.map(|one| one.addresses[0].to_string()).as_deref(),
        Some("192.0.2.9:443")
    );
}

#[test]
fn a_wled_strip() {
    let seen = by_service(&announced(
        "_wled._tcp",
        "Shelf",
        "wled-aa0002.local",
        80,
        &["mac=02005eaa0002"],
    ));
    assert_eq!(
        short(seen.as_ref()),
        Some((Kind::Wled, "Shelf", "", "02005eaa0002"))
    );
    assert!(has(seen.as_ref(), "mac:02005eaa0002"));
}

/// The keys are those that Home Assistant reads.
#[test]
fn a_monitor_for_the_air() {
    let monitor = |txt: &[&str]| {
        let host = "airgradient_02005eaa0009.local";
        by_service(&announced(
            "_airgradient._tcp",
            "airgradient_02005eaa0009",
            host,
            80,
            txt,
        ))
    };
    let seen = monitor(&["model=I-9PSL", "serialno=02005EAA0009", "fw_ver=3.1.4"]);
    let name = "airgradient_02005eaa0009";
    assert_eq!(
        short(seen.as_ref()),
        Some((Kind::AirMonitor, name, "I-9PSL", "02005eaa0009"))
    );
    assert!(has(seen.as_ref(), "mac:02005eaa0009"));
    assert_eq!(detail(seen.as_ref(), "version"), Some("3.1.4"));
    // One that does not say which one it is goes by its name.
    assert_eq!(
        short(monitor(&[]).as_ref()),
        Some((Kind::AirMonitor, name, "", name))
    );
}

#[test]
fn an_esphome_device() {
    let txt = [
        "friendly_name=Boiler room",
        "mac=02005eaa0003",
        "board=esp32dev",
        "version=2026.5.0",
        "api_encryption=Noise_NNpsk0_25519_ChaChaPoly_SHA256",
    ];
    let seen = by_service(&announced(
        "_esphomelib._tcp",
        "boiler",
        "boiler.local",
        6053,
        &txt,
    ));
    let seen = seen.as_ref();
    assert_eq!(
        short(seen),
        Some((Kind::EspHome, "Boiler room", "esp32dev", "02005eaa0003"))
    );
    assert_eq!(detail(seen, "needs_key"), Some("yes"));
    assert_eq!(detail(seen, "host"), Some("boiler.local"));
    let open = by_service(&announced(
        "_esphomelib._tcp",
        "boiler",
        "boiler.local",
        6053,
        &["mac=02005eaa0003"],
    ));
    assert_eq!(short(open.as_ref()).map(|one| one.1), Some("boiler"));
    assert_eq!(detail(open.as_ref(), "needs_key"), None);
}

#[test]
fn a_shelly_of_every_generation() {
    let new = by_service(&announced(
        "_shelly._tcp",
        "shellyplus1pm-02005eaa0004",
        "ShellyPlus1PM-02005EAA0004.local",
        80,
        &["gen=2", "app=Plus1PM", "ver=1.4.0"],
    ));
    let new = new.as_ref();
    assert_eq!(
        short(new),
        Some((
            Kind::Shelly,
            "shellyplus1pm-02005eaa0004",
            "Plus1PM",
            "02005eaa0004"
        ))
    );
    assert_eq!(detail(new, "generation"), Some("2"));
    assert!(has(new, "mac:02005eaa0004"));

    let old = by_service(&announced(
        "_http._tcp",
        "shelly1-02005EAA0005",
        "shelly1.local",
        80,
        &["id=shelly1-02005EAA0005", "arch=esp8266"],
    ));
    assert_eq!(
        short(old.as_ref()).map(|one| (one.0, one.3)),
        Some((Kind::Shelly, "02005eaa0005"))
    );

    // Some have only the last half of their address in the name.
    let short_name = by_service(&announced(
        "_http._tcp",
        "shelly1-AA0006",
        "s.local",
        80,
        &[],
    ));
    assert_eq!(
        short(short_name.as_ref()).map(|one| (one.0, one.3)),
        Some((Kind::Shelly, "shelly1-aa0006"))
    );
}

#[test]
fn tasmota_and_free_at_home_and_no_other_page_in_the_network() {
    let tasmota = by_service(&announced(
        "_http._tcp",
        "tasmota-AA0007-0007",
        "tasmota-AA0007-0007.local",
        80,
        &[],
    ));
    assert_eq!(
        short(tasmota.as_ref()),
        Some((
            Kind::Tasmota,
            "tasmota-AA0007-0007",
            "",
            "tasmota-aa0007-0007"
        ))
    );
    assert!(has(tasmota.as_ref(), "tasmota:aa0007"));
    let sysap = by_service(&announced(
        "_http._tcp",
        "free@home SysAP",
        "sysap.local",
        80,
        &[],
    ));
    assert_eq!(
        short(sysap.as_ref()).map(|one| one.0),
        Some(Kind::FreeAtHome)
    );
    let page = by_service(&announced("_http._tcp", "My page", "pc.local", 80, &[]));
    assert_eq!(page, None);
}

#[test]
fn a_matter_device_that_waits_and_one_that_has_a_home() {
    let txt = ["D=2748", "CM=1", "VP=65522+77", "DN=Reading lamp"];
    let waits = by_service(&announced(
        "_matterc._udp",
        "1A2B3C4D5E6F7081",
        "02005EAA0008.local",
        5540,
        &txt,
    ));
    let waits = waits.as_ref();
    assert_eq!(
        short(waits),
        Some((Kind::MatterToAdd, "Reading lamp", "", "1a2b3c4d5e6f7081"))
    );
    assert_eq!(detail(waits, "discriminator"), Some("2748"));
    assert_eq!(detail(waits, "maker_and_product"), Some("65522+77"));
    assert!(has(waits, "mac:02005eaa0008"), "the name of its computer");

    let closed = ["D=2748", "CM=0"];
    let closed = announced(
        "_matterc._udp",
        "1A2B3C4D5E6F7081",
        "h.local",
        5540,
        &closed,
    );
    assert_eq!(by_service(&closed), None, "it does not let anybody add it");

    let at_home = by_service(&announced(
        "_matter._tcp",
        "0A0B0C0D0E0F1011-00000000000000A1",
        "02005EAA0008.local",
        5540,
        &["SII=500"],
    ));
    let at_home = at_home.as_ref();
    assert_eq!(
        short(at_home).map(|one| (one.0, one.1)),
        Some((Kind::Matter, ""))
    );
    assert!(has(at_home, "mac:02005eaa0008"));
}

#[test]
fn a_matter_device_in_a_thread_network_has_a_longer_name_for_its_computer() {
    let seen = by_service(&announced(
        "_matter._tcp",
        "0A0B0C0D0E0F1011-00000000000000A2",
        "02005EFFFEAA0009.local",
        5540,
        &[],
    ));
    assert!(has(seen.as_ref(), "eui:02005efffeaa0009"));
}

#[test]
fn an_accessory_for_apple_home() {
    let txt = [
        "id=02:00:5E:AA:00:10",
        "md=Thermostat X",
        "sf=1",
        "ci=9",
        "c#=1",
    ];
    let seen = by_service(&announced("_hap._tcp", "Living room", "t.local", 80, &txt));
    let seen = seen.as_ref();
    assert_eq!(
        short(seen),
        Some((
            Kind::HomeKit,
            "Living room",
            "Thermostat X",
            "02:00:5e:aa:00:10"
        ))
    );
    assert_eq!(detail(seen, "has_a_home"), None);
    // It looks like a hardware address and is a number of chance.
    assert!(!has(seen, "mac:02005eaa0010"));
    assert!(has(seen, "homekit:02:00:5e:aa:00:10"));
    let paired = ["id=02:00:5E:AA:00:10", "md=Thermostat X", "sf=0"];
    let paired = by_service(&announced(
        "_hap._tcp",
        "Living room",
        "t.local",
        80,
        &paired,
    ));
    assert_eq!(detail(paired.as_ref(), "has_a_home"), Some("yes"));
    let nameless = announced("_hap._tcp", "Living room", "t.local", 80, &["md=x"]);
    assert_eq!(by_service(&nameless), None, "nobody could recognise it");
}

#[test]
fn a_sonos_speaker_in_its_room() {
    let seen = by_service(&announced(
        "_sonos._tcp",
        "RINCON_02005EAA001101400@Kitchen",
        "Sonos-02005EAA0011.local",
        1443,
        &["bootseq=1"],
    ));
    let seen = seen.as_ref();
    assert_eq!(
        short(seen),
        Some((Kind::Sonos, "Kitchen", "", "RINCON_02005EAA001101400"))
    );
    assert!(has(seen, "mac:02005eaa0011"));
}

#[test]
fn a_chromecast_and_no_group_of_them() {
    let id = "id=0123456789abcdef0123456789abcdef";
    let seen = by_service(&announced(
        "_googlecast._tcp",
        "Chromecast-0123456789abcdef0123456789abcdef",
        "c.local",
        8009,
        &[id, "md=Chromecast Ultra", "fn=TV upstairs"],
    ));
    assert_eq!(
        short(seen.as_ref()),
        Some((
            Kind::Chromecast,
            "TV upstairs",
            "Chromecast Ultra",
            "01234567-89ab-cdef-0123-456789abcdef"
        ))
    );
    let group = announced(
        "_googlecast._tcp",
        "Google-Cast-Group-1",
        "c.local",
        42000,
        &[id, "md=Google Cast Group", "fn=Everywhere"],
    );
    assert_eq!(by_service(&group), None);
}

#[test]
fn a_speaker_with_airplay_in_both_its_ways() {
    let one = by_service(&announced(
        "_airplay._tcp",
        "Bedroom",
        "Bedroom.local",
        7000,
        &["deviceid=02:00:5E:AA:00:12", "model=AudioAccessory5,1"],
    ));
    assert_eq!(
        short(one.as_ref()),
        Some((
            Kind::AirPlay,
            "Bedroom",
            "AudioAccessory5,1",
            "02005eaa0012"
        ))
    );
    let two = by_service(&announced(
        "_raop._tcp",
        "02005EAA0012@Bedroom",
        "Bedroom.local",
        7000,
        &["am=AudioAccessory5,1"],
    ));
    assert_eq!(short(two.as_ref()), short(one.as_ref()));
}

#[test]
fn a_printer() {
    let txt = [
        "ty=LaserWriter 9",
        "UUID=0A000000-0000-4000-8000-02005EAA0013",
        "note=Office",
    ];
    for service in ["_ipp._tcp", "_ipps._tcp"] {
        let seen = by_service(&announced(
            service,
            "LaserWriter @ home",
            "p.local",
            631,
            &txt,
        ));
        assert_eq!(
            short(seen.as_ref()),
            Some((
                Kind::Printer,
                "LaserWriter @ home",
                "LaserWriter 9",
                "0a000000-0000-4000-8000-02005eaa0013"
            ))
        );
    }
}

// --- by its description ------------------------------------------------------

fn described(description: &Description, bridge: Option<&str>) -> Option<Sighting> {
    let place = SocketAddr::new(at("192.0.2.9"), 80);
    by_description(&Described {
        uuid: "0a000000-0000-4000-8000-02005eaa0020",
        place,
        description: Some(description),
        hue_bridge: bridge,
        heard: Instant::now(),
    })
}

fn text(text: &str) -> Option<String> {
    clean(text)
}

#[test]
fn a_hue_bridge_by_its_description_is_the_same_as_by_its_service() {
    let seen = described(
        &Description {
            name: text("Hue Bridge (192.0.2.9)"),
            maker: text("Signify"),
            model: text("Philips hue bridge 2015"),
            model_number: text("BSB002"),
            serial: text("02005eaa0001"),
            ..Description::default()
        },
        Some("02005EFFFEAA0001"),
    );
    let seen = seen.as_ref();
    assert_eq!(
        short(seen).map(|one| (one.0, one.3)),
        Some((Kind::HueBridge, "02005efffeaa0001"))
    );
    assert!(has(seen, "mac:02005eaa0001") && has(seen, "hue:02005efffeaa0001"));
    // Its answer has the port of the description, and the bridge is at 443.
    assert_eq!(seen.map(|one| one.addresses[0].port()), Some(443));
}

#[test]
fn a_gateway_of_somebody_else_that_says_the_name_of_philips_is_no_hue_bridge() {
    let seen = described(
        &Description {
            name: text("Phoscon-GW"),
            maker: text("Royal Philips Electronics"),
            maker_page: text("http://www.dresden-elektronik.de"),
            serial: text("02005eaa0023"),
            model: text("Philips hue bridge 2015"),
            ..Description::default()
        },
        None,
    );
    assert_eq!(seen, None);
}

#[test]
fn a_unifi_console_a_sonos_speaker_a_router_and_a_printer() {
    let console = described(
        &Description {
            name: text("Home"),
            maker: text("Ubiquiti Networks"),
            about_model: text("UniFi Dream Machine Pro"),
            serial: text("02005eaa0021"),
            kind: text("urn:schemas-upnp-org:device:InternetGatewayDevice:1"),
            ..Description::default()
        },
        None,
    );
    let console = console.as_ref();
    assert_eq!(
        short(console),
        Some((
            Kind::UnifiConsole,
            "Home",
            "UniFi Dream Machine Pro",
            "02005eaa0021"
        ))
    );
    assert_eq!(console.map(|one| one.addresses[0].port()), Some(443));

    let speaker = described(
        &Description {
            name: text("192.0.2.9 - Sonos One - RINCON_02005EAA002201400"),
            maker: text("Sonos, Inc."),
            model: text("Sonos One"),
            kind: text("urn:schemas-upnp-org:device:ZonePlayer:1"),
            udn: text("uuid:RINCON_02005EAA002201400"),
            room: text("Bath"),
            ..Description::default()
        },
        None,
    );
    assert_eq!(
        short(speaker.as_ref()),
        Some((Kind::Sonos, "Bath", "Sonos One", "RINCON_02005EAA002201400"))
    );
    assert!(has(speaker.as_ref(), "mac:02005eaa0022"));

    let router = described(
        &Description {
            name: text("Box at the stairs"),
            model: text("Box 7"),
            kind: text("urn:schemas-upnp-org:device:InternetGatewayDevice:2"),
            ..Description::default()
        },
        None,
    );
    assert_eq!(
        short(router.as_ref()),
        Some((
            Kind::Router,
            "Box at the stairs",
            "Box 7",
            "0a000000-0000-4000-8000-02005eaa0020"
        ))
    );
    let printer = Description {
        kind: text("urn:schemas-upnp-org:device:Printer:1"),
        ..Description::default()
    };
    assert_eq!(
        short(described(&printer, None).as_ref()).map(|one| one.0),
        Some(Kind::Printer)
    );
    let other = Description {
        kind: text("urn:schemas-upnp-org:device:MediaServer:1"),
        ..Description::default()
    };
    assert_eq!(described(&other, None), None);
}

#[test]
fn a_hue_bridge_is_known_by_its_answer_before_its_description_is_read() {
    let seen = by_description(&Described {
        uuid: "0a000000-0000-4000-8000-02005eaa0020",
        place: SocketAddr::new(at("192.0.2.9"), 80),
        description: None,
        hue_bridge: Some("02005EFFFEAA0001"),
        heard: Instant::now(),
    });
    assert_eq!(short(seen.as_ref()).map(|one| one.0), Some(Kind::HueBridge));
}

// --- by what it says at the USB ----------------------------------------------

fn stick(vendor: u16, product: u16, maker: &str, name: &str) -> Kind {
    by_usb(&Usb {
        vendor,
        product,
        maker: clean(maker),
        name: clean(name),
        serial: None,
        interface: None,
        interface_name: None,
        path: "/dev/ttyUSB0".into(),
    })
    .kind
}

#[test]
fn sticks_for_zigbee_thread_and_z_wave() {
    use Kind::{SerialStick, ThreadStick, ZWaveStick, ZigbeeOrThreadStick, ZigbeeStick};
    for (vendor, product, maker, name, kind) in [
        (
            0x10c4,
            0xea60,
            "Nabu Casa",
            "SkyConnect v1.0",
            ZigbeeOrThreadStick,
        ),
        (
            0x10c4,
            0xea60,
            "Nabu Casa",
            "Home Assistant Connect ZBT-1",
            ZigbeeOrThreadStick,
        ),
        (0x303a, 0x831a, "Nabu Casa", "ZBT-2", ZigbeeOrThreadStick),
        (0x303a, 0x4001, "Nabu Casa", "ZBT-2", ZigbeeOrThreadStick),
        (0x303a, 0x4001, "Nabu Casa", "ZWA-2", ZWaveStick),
        (
            0x10c4,
            0xea60,
            "Itead",
            "Sonoff Zigbee 3.0 USB Dongle Plus",
            ZigbeeStick,
        ),
        (
            0x1a86,
            0x55d4,
            "ITEAD",
            "SONOFF Zigbee 3.0 USB Dongle Plus V2",
            ZigbeeStick,
        ),
        (
            0x10c4,
            0xea60,
            "SONOFF",
            "SONOFF Dongle Plus MG24",
            ZigbeeStick,
        ),
        (
            0x10c4,
            0xea60,
            "SONOFF",
            "SONOFF Dongle Max MG24",
            ZigbeeStick,
        ),
        (
            0x10c4,
            0xea60,
            "SONOFF",
            "Sonoff Dongle Lite MG21",
            ZigbeeStick,
        ),
        (
            0x303a,
            0x4001,
            "SONOFF",
            "SONOFF Dongle Max CC2674P10",
            ZigbeeStick,
        ),
        (
            0x1cf1,
            0x0030,
            "dresden elektronik",
            "ConBee II",
            ZigbeeStick,
        ),
        (0x0403, 0x6015, "FTDI", "ConBee", ZigbeeStick),
        (0x10c4, 0xea60, "Silicon Labs", "CC2652 stick", ZigbeeStick),
        (0x1a86, 0x7523, "x", "TubesZB", ZigbeeStick),
        (0x0658, 0x0200, "", "", ZWaveStick),
        (0x10c4, 0xea60, "SONOFF", "SONOFF ZWave Dongle", ZWaveStick),
        (
            0x1915,
            0xcafe,
            "Nordic",
            "nRF52840 OpenThread Device",
            ThreadStick,
        ),
        (
            0x10c4,
            0xea60,
            "Silicon Labs",
            "CP2102 USB to UART Bridge Controller",
            SerialStick,
        ),
        (0x2341, 0x0043, "Arduino", "Uno", SerialStick),
    ] {
        assert_eq!(stick(vendor, product, maker, name), kind, "{maker} {name}");
    }
}

#[test]
fn one_stick_with_two_radios_is_two() {
    let part = |interface: &str, interface_name: &str| {
        by_usb(&Usb {
            vendor: 0x10c4,
            product: 0x8a2a,
            maker: clean("Silicon Labs"),
            name: clean("HubZ Smart Home Controller"),
            serial: clean("61200001"),
            interface: Some(interface.to_owned()),
            interface_name: clean(interface_name),
            path: format!("/dev/ttyUSB{interface}").into(),
        })
    };
    let one = part("00", "HubZ Z-Wave Com Port");
    let two = part("01", "HubZ ZigBee Com Port");
    assert_eq!((one.kind, two.kind), (Kind::ZWaveStick, Kind::ZigbeeStick));
    assert!(one.ids.is_disjoint(&two.ids));
    assert_eq!(one.unique_id, "10c4:8a2a:61200001:00");
    assert_eq!(one.path.as_deref(), Some("/dev/ttyUSB00".as_ref()));
}

// --- KNX and UniFi -----------------------------------------------------------

#[test]
fn a_knx_gateway() {
    let seen = by_knx(
        &crate::knx::Gateway {
            place: SocketAddr::new(at("192.0.2.9"), 3671),
            name: text("IP Interface"),
            serial: "00fa01020304".to_owned(),
            mac: "02005eaa0030".to_owned(),
            individual_address: "1.1.250".to_owned(),
        },
        Instant::now(),
    );
    assert_eq!(
        short(Some(&seen)),
        Some((Kind::KnxGateway, "IP Interface", "", "00fa01020304"))
    );
    assert_eq!(detail(Some(&seen), "individual_address"), Some("1.1.250"));
    assert!(has(Some(&seen), "mac:02005eaa0030"));
}

#[test]
fn what_a_unifi_device_is_by_its_model() {
    let kind = |platform: &str, is_console: bool| {
        by_unifi(
            &crate::unifi::Reply {
                mac: Some("02005eaa0040".to_owned()),
                name: text("Front"),
                platform: text(platform),
                model: None,
                addresses: Vec::new(),
                is_console,
            },
            at("192.0.2.9"),
            Instant::now(),
        )
        .map(|one| one.kind)
    };
    assert_eq!(kind("UVC G4 Doorbell", false), Some(Kind::UnifiDoorbell));
    assert_eq!(kind("UVC G4 Bullet", false), Some(Kind::UnifiCamera));
    assert_eq!(kind("UDMPRO", true), Some(Kind::UnifiConsole));
    assert_eq!(kind("U7PG2", false), Some(Kind::UnifiNetwork));
}

#[test]
fn a_console_is_at_all_its_addresses_and_first_where_it_has_answered() {
    let reply = crate::unifi::Reply {
        mac: Some("02005eaa0040".to_owned()),
        addresses: vec![[192, 0, 2, 1].into(), [198, 51, 100, 1].into()],
        is_console: true,
        ..crate::unifi::Reply::default()
    };
    let seen = by_unifi(&reply, at("198.51.100.1"), Instant::now());
    let places: Vec<_> = seen.iter().flat_map(Sighting::ips).collect();
    assert_eq!(places, [at("198.51.100.1"), at("192.0.2.1")]);
}

#[test]
fn a_unifi_device_that_does_not_say_who_it_is_is_left_out() {
    let nobody = crate::unifi::Reply::default();
    assert_eq!(by_unifi(&nobody, at("192.0.2.9"), Instant::now()), None);
}

#[test]
fn a_stick_the_hub_cannot_talk_to_says_with_what_radio_it_works() {
    for (vendor, product, name, radio) in [
        (
            0x10c4,
            0xea60,
            "Sonoff Zigbee 3.0 USB Dongle Plus",
            Some("znp"),
        ),
        (0x303a, 0x4001, "SONOFF Dongle Max CC2674P10", Some("znp")),
        (0x10c4, 0xea60, "CC2652 stick", Some("znp")),
        (0x1a86, 0x7523, "TubesZB CC2652", Some("znp")),
        (0x1a86, 0x7523, "ZigStar stick", Some("znp")),
        (0x10c4, 0xea60, "SMLIGHT SLZB-07p7", Some("znp")),
        (0x10c4, 0xea60, "SMLIGHT SLZB-07p10", Some("znp")),
        (0x10c4, 0xea60, "SMLIGHT SLZB-07", None),
        (0x1cf1, 0x0030, "ConBee II", Some("deconz")),
        (0x0403, 0x6015, "ConBee", Some("deconz")),
        (0x0403, 0x6015, "ZiGate", Some("zigate")),
        (0x1a86, 0x55d4, "SONOFF Zigbee 3.0 USB Dongle Plus V2", None),
        // The same one, built with the chip of the older one.
        (0x10c4, 0xea60, "Sonoff Zigbee 3.0 USB Dongle Plus V2", None),
        (0x10c4, 0xea60, "SONOFF Dongle Plus MG24", None),
        (0x10c4, 0xea60, "SONOFF Dongle Max MG24", None),
        (0x10c4, 0xea60, "SkyConnect v1.0", None),
        (0x303a, 0x831a, "ZBT-2", None),
        // Both sorts have this name.
        (0x1a86, 0x7523, "TubesZB", None),
        // No Zigbee stick at all.
        (0x2341, 0x0043, "Board 2652", None),
    ] {
        let seen = by_usb(&Usb {
            vendor,
            product,
            maker: None,
            name: clean(name),
            serial: None,
            interface: None,
            interface_name: None,
            path: "/dev/ttyUSB0".into(),
        });
        assert_eq!(detail(Some(&seen), "radio"), radio, "{name}");
    }
}

#[test]
fn a_solar_inverter_says_where_and_with_which_number_it_is_asked() {
    let seen = |txt: &[&str]| {
        let seen = announced("_solaredge-modbus._tcp", "Roof 7", "Roof.local", 1502, txt);
        by_service(&seen)
    };
    let one = seen(&["MODBUS_ID=3"]);
    let expected = (Kind::SolarInverter, "Roof 7", "", "roof 7");
    assert_eq!(short(one.as_ref()), Some(expected));
    assert_eq!(detail(one.as_ref(), "unit"), Some("3"));
    assert!(has(one.as_ref(), "host:roof.local"));
    // The usual one, or none that there is.
    for txt in [
        &[][..],
        &["MODBUS_ID=1"],
        &["MODBUS_ID=0"],
        &["MODBUS_ID=248"],
        &["MODBUS_ID=x"],
    ] {
        assert_eq!(detail(seen(txt).as_ref(), "unit"), None, "{txt:?}");
    }
}

#[test]
fn a_robot_vacuum_has_the_name_of_its_people_or_its_own() {
    let seen = |more: &[&str]| {
        let txt = [
            &["id=PlainBlueFox", "model=X1", "manufacturer=Example"],
            more,
        ]
        .concat();
        let name = "Valetudo PlainBlueFox";
        let seen = announced(
            "_valetudo._tcp",
            name,
            "valetudo-plainbluefox.local",
            80,
            &txt,
        );
        by_service(&seen)
    };
    let one = seen(&["name=Robbie"]);
    let expected = (Kind::RobotVacuum, "Robbie", "X1", "plainbluefox");
    assert_eq!(short(one.as_ref()), Some(expected));
    assert!(has(one.as_ref(), "valetudo:plainbluefox"));
    let one = seen(&[]);
    assert_eq!(
        short(one.as_ref()).map(|one| one.1),
        Some("Valetudo PlainBlueFox")
    );
}
