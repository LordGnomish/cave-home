// SPDX-License-Identifier: Apache-2.0
//! What a device can be, and what a family calls it.

use serde::{Deserialize, Serialize};

/// A language of the home.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Language {
    #[default]
    English,
    German,
    Turkish,
}

impl Language {
    pub const ALL: [Self; 3] = [Self::English, Self::German, Self::Turkish];

    /// The one of the three texts that is in this language.
    pub(crate) const fn of(self, [english, german, turkish]: [&'static str; 3]) -> &'static str {
        match self {
            Self::English => english,
            Self::German => german,
            Self::Turkish => turkish,
        }
    }
}

/// What a device is.
///
/// The order says which one counts when a device can be seen in several ways:
/// the first one. A Hue bridge can be added to Apple Home as well, but it is a
/// Hue bridge.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum Kind {
    HueBridge,
    Wled,
    EspHome,
    Shelly,
    Tasmota,
    FreeAtHome,
    KnxGateway,
    /// An inverter that speaks `SunSpec`.
    SolarInverter,
    /// It measures the air of a room, from `AirGradient`.
    AirMonitor,
    /// With `Valetudo`.
    RobotVacuum,
    /// What the other `UniFi` devices are managed with, a Dream Machine or a
    /// video recorder.
    UnifiConsole,
    UnifiDoorbell,
    UnifiCamera,
    /// An access point, a switch or another part of the network.
    UnifiNetwork,
    ZigbeeStick,
    /// It can do either, and does what its firmware is for.
    ZigbeeOrThreadStick,
    ThreadStick,
    ZWaveStick,
    Sonos,
    Chromecast,
    Router,
    /// A Matter device that waits for somebody to add it.
    MatterToAdd,
    /// An accessory for Apple Home.
    HomeKit,
    /// A Matter device that belongs to a home already, this one or another.
    Matter,
    /// Something that plays what an iPhone sends to it.
    AirPlay,
    Printer,
    /// Something with a serial port at the USB, whose name does not say what
    /// it is for.
    SerialStick,
}

impl Kind {
    pub const ALL: [Self; 27] = [
        Self::HueBridge,
        Self::Wled,
        Self::EspHome,
        Self::Shelly,
        Self::Tasmota,
        Self::FreeAtHome,
        Self::KnxGateway,
        Self::SolarInverter,
        Self::AirMonitor,
        Self::RobotVacuum,
        Self::UnifiConsole,
        Self::UnifiDoorbell,
        Self::UnifiCamera,
        Self::UnifiNetwork,
        Self::ZigbeeStick,
        Self::ZigbeeOrThreadStick,
        Self::ThreadStick,
        Self::ZWaveStick,
        Self::Sonos,
        Self::Chromecast,
        Self::Router,
        Self::MatterToAdd,
        Self::HomeKit,
        Self::Matter,
        Self::AirPlay,
        Self::Printer,
        Self::SerialStick,
    ];

    /// Whether the home can take it in. The others are only seen: nothing in
    /// the home is for them.
    #[must_use]
    pub const fn can_be_taken_in(self) -> bool {
        !matches!(
            self,
            Self::Sonos
                | Self::Chromecast
                | Self::Router
                | Self::Matter
                | Self::AirPlay
                | Self::Printer
                | Self::SerialStick
        )
    }

    /// Whether this is only one of the ways in which another device can be
    /// seen, when both are at the same address.
    pub(crate) const fn is_a_side(self) -> bool {
        matches!(
            self,
            Self::Router
                | Self::MatterToAdd
                | Self::HomeKit
                | Self::Matter
                | Self::AirPlay
                | Self::Printer
        )
    }

    /// What it is called.
    #[must_use]
    pub const fn name(self, language: Language) -> &'static str {
        language.of(match self {
            Self::HueBridge => ["Hue bridge", "Hue Bridge", "Hue köprüsü"],
            Self::Wled => ["LED strip", "LED-Streifen", "LED şerit"],
            Self::EspHome => ["ESPHome device", "ESPHome-Gerät", "ESPHome cihazı"],
            Self::Shelly => ["Shelly device", "Shelly-Gerät", "Shelly cihazı"],
            Self::Tasmota => ["Tasmota device", "Tasmota-Gerät", "Tasmota cihazı"],
            Self::FreeAtHome => ["free@home system", "free@home-Anlage", "free@home sistemi"],
            Self::KnxGateway => ["KNX system", "KNX-Anlage", "KNX sistemi"],
            Self::SolarInverter => ["solar inverter", "Wechselrichter", "güneş invertörü"],
            Self::AirMonitor => ["air monitor", "Luftmessgerät", "hava ölçer"],
            Self::RobotVacuum => ["robot vacuum", "Saugroboter", "robot süpürge"],
            Self::UnifiConsole => ["UniFi console", "UniFi-Konsole", "UniFi konsolu"],
            Self::UnifiDoorbell => ["UniFi doorbell", "UniFi-Türklingel", "UniFi kapı zili"],
            Self::UnifiCamera => ["UniFi camera", "UniFi-Kamera", "UniFi kamerası"],
            Self::UnifiNetwork => [
                "UniFi network device",
                "UniFi-Netzwerkgerät",
                "UniFi ağ cihazı",
            ],
            Self::ZigbeeStick => ["Zigbee stick", "Zigbee-Stick", "Zigbee çubuğu"],
            Self::ZigbeeOrThreadStick => [
                "stick for Zigbee or Thread",
                "Stick für Zigbee oder Thread",
                "Zigbee ya da Thread çubuğu",
            ],
            Self::ThreadStick => ["Thread stick", "Thread-Stick", "Thread çubuğu"],
            Self::ZWaveStick => ["Z-Wave stick", "Z-Wave-Stick", "Z-Wave çubuğu"],
            Self::Sonos => ["Sonos speaker", "Sonos-Lautsprecher", "Sonos hoparlörü"],
            Self::Chromecast => [
                "Chromecast or speaker",
                "Chromecast oder Lautsprecher",
                "Chromecast ya da hoparlör",
            ],
            Self::Router => ["router", "Router", "modem"],
            Self::MatterToAdd => [
                "new Matter device",
                "neues Matter-Gerät",
                "yeni Matter cihazı",
            ],
            Self::HomeKit => [
                "device for Apple Home",
                "Gerät für Apple Home",
                "Apple Home cihazı",
            ],
            Self::Matter => ["Matter device", "Matter-Gerät", "Matter cihazı"],
            Self::AirPlay => [
                "TV or speaker with AirPlay",
                "Fernseher oder Lautsprecher mit AirPlay",
                "AirPlay'li televizyon ya da hoparlör",
            ],
            Self::Printer => ["printer", "Drucker", "yazıcı"],
            Self::SerialStick => ["USB stick", "USB-Stick", "USB çubuğu"],
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn every_kind_has_a_name_of_its_own_in_every_language() {
        for language in Language::ALL {
            let names: BTreeSet<_> = Kind::ALL.iter().map(|kind| kind.name(language)).collect();
            assert_eq!(names.len(), Kind::ALL.len());
            assert!(names.iter().all(|name| !name.is_empty()));
        }
    }

    #[test]
    fn no_name_has_a_word_for_technicians_in_it() {
        for name in Language::ALL
            .iter()
            .flat_map(|language| Kind::ALL.map(|kind| kind.name(*language)))
        {
            for word in [
                "mdns",
                "ssdp",
                "upnp",
                "gateway",
                "coordinator",
                "serial",
                "ip",
            ] {
                assert!(
                    !name.to_lowercase().split(' ').any(|part| part == word),
                    "{name}"
                );
            }
        }
    }

    #[test]
    fn the_name_in_the_file_leads_back_to_the_kind() -> Result<(), serde_json::Error> {
        for kind in Kind::ALL {
            let text = serde_json::to_string(&kind)?;
            assert_eq!(serde_json::from_str::<Kind>(&text)?, kind);
        }
        Ok(())
    }
}
