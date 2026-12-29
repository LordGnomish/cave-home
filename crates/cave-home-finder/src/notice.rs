// SPDX-License-Identifier: Apache-2.0
//! A device that was found, in the words for a family: what it is, where it is,
//! and what to do with it. A page, a command and the log show the same.

use crate::found::{Found, Place, Standing};
use crate::kind::{Kind, Language};
use serde::Serialize;
use std::net::{IpAddr, SocketAddr};

/// Where it says what a home can take in. Not every version can do the same.
pub const WHAT_IT_CAN: &str =
    "https://github.com/LordGnomish/cave-home/blob/main/docs/devices/README.md";

/// The same for a free@home system, which needs a name and a password.
const FREE_AT_HOME: &str =
    "https://github.com/LordGnomish/cave-home/blob/main/docs/devices/free-at-home.md";

/// The same for a Zigbee stick: it says which ones fit.
const ZIGBEE: &str = "https://github.com/LordGnomish/cave-home/blob/main/docs/devices/zigbee.md";

/// The same for a robot vacuum. It can sign in at the home, or have its address
/// in the settings.
const ROBOT_VACUUMS: &str =
    "https://github.com/LordGnomish/cave-home/blob/main/docs/devices/robot-vacuums.md";

/// The same for a `UniFi` console, which needs an account for the home, and for the
/// cameras and doorbells that belong to it.
const UNIFI: &str = "https://github.com/LordGnomish/cave-home/blob/main/docs/devices/unifi.md";

/// The place for a value in a sentence.
const VALUE: &str = "{}";

/// What brings a device into the home.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Step {
    /// A command to type on the hub.
    Command(String),
    /// A line to write into `configuration.yaml`, before the hub is started
    /// again.
    Line(String),
    /// Something to enter in the settings of the device, which are at this
    /// address.
    AtDevice(String),
    /// More than fits into a line: what to do stands on this page.
    Page(String),
    /// The home has no part for this kind yet.
    NotYet,
    /// Nothing: it is there already, or nobody wants it, or the home has no use
    /// for it.
    Nothing,
}

/// A device for somebody who reads.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Notice {
    /// What `ignore` takes.
    pub id: String,
    pub kind: Kind,
    /// The kind in the language of the reader.
    pub what: String,
    /// What the device calls itself.
    pub name: Option<String>,
    pub model: Option<String>,
    /// Its address, or the path of a stick.
    pub place: Option<String>,
    pub standing: Standing,
    /// Whether the home can take in this kind at all, one day.
    pub can_be_taken_in: bool,
    pub step: Step,
    /// What to do, as a sentence in the language of the reader.
    pub todo: String,
}

impl Notice {
    /// `options` is what every command of this home needs behind it, ` --data-dir
    /// /srv/home` say; empty for most.
    #[must_use]
    pub fn of(found: &Found, language: Language, options: &str) -> Self {
        let step = step(found, options);
        Self {
            id: found.id.clone(),
            kind: found.kind,
            what: found.kind.name(language).to_owned(),
            name: found.name.clone(),
            model: found.model.clone(),
            place: place(&found.place),
            standing: found.standing,
            can_be_taken_in: found.kind.can_be_taken_in(),
            todo: sentence(found, &step, language),
            step,
        }
    }

    /// What it is and where, as in `Hue bridge "Hall" at 192.0.2.21`, in English
    /// as the log and the commands are.
    #[must_use]
    pub fn in_short(&self) -> String {
        // A name with these marks could read like a sentence of ours.
        let name = self.name.as_ref().map(|name| name.replace(['"', '`'], "'"));
        let name = name.map(|name| format!(" \"{name}\""));
        let place = self.place.as_ref().map(|place| format!(" at {place}"));
        let [name, place] = [name, place].map(Option::unwrap_or_default);
        format!("{}{name}{place}", self.what)
    }
}

/// The address a person types: the first one of IPv4, if there is one.
fn address(addresses: &[SocketAddr]) -> Option<String> {
    let best = addresses.iter().find(|one| one.is_ipv4());
    let best = best.or_else(|| addresses.first())?;
    Some(match best {
        SocketAddr::V6(one) if one.scope_id() != 0 => format!("{}%{}", one.ip(), one.scope_id()),
        one => one.ip().to_string(),
    })
}

fn place(place: &Place) -> Option<String> {
    match place {
        Place::Network(addresses) => address(addresses),
        Place::Stick(path) => Some(path.display().to_string()),
    }
}

fn step(found: &Found, options: &str) -> Step {
    if found.standing != Standing::New || !found.kind.can_be_taken_in() {
        return Step::Nothing;
    }
    // What the adapters take is an address of IPv4.
    let ip = match &found.place {
        Place::Network(addresses) => addresses.iter().map(SocketAddr::ip).find(IpAddr::is_ipv4),
        Place::Stick(_) => None,
    };
    match (found.kind, ip) {
        (Kind::HueBridge, Some(ip)) => {
            Step::Command(format!("sudo cave-home hue pair {ip}{options}"))
        }
        // It asks for the code on the box, and finds the device by that.
        (Kind::MatterToAdd, _) => Step::Command(format!("sudo cave-home matter add{options}")),
        (Kind::KnxGateway, Some(ip)) => Step::Line(format!("knx: {{tunneling: {{host: {ip}}}}}")),
        (Kind::EspHome, Some(ip)) => Step::Line(esphome(found, ip)),
        (Kind::Wled, Some(ip)) => Step::Line(wled(found, ip)),
        (Kind::Tasmota, Some(ip)) => Step::AtDevice(format!("http://{ip}")),
        (Kind::FreeAtHome, _) => Step::Page(FREE_AT_HOME.to_owned()),
        (Kind::AirMonitor, Some(ip)) => Step::Line(airgradient(found, ip)),
        (Kind::SolarInverter, Some(ip)) => Step::Line(sunspec(found, ip)),
        (Kind::RobotVacuum, _) => Step::Page(ROBOT_VACUUMS.to_owned()),
        (Kind::ZigbeeStick | Kind::ZigbeeOrThreadStick, _)
            if found.details.contains_key("radio") =>
        {
            Step::NotYet
        }
        (Kind::ZigbeeStick | Kind::ZigbeeOrThreadStick, _) => Step::Page(ZIGBEE.to_owned()),
        (Kind::UnifiConsole | Kind::UnifiCamera | Kind::UnifiDoorbell, _) => {
            Step::Page(UNIFI.to_owned())
        }
        _ => Step::NotYet,
    }
}

/// The section for one inverter of `SolarEdge`.
fn sunspec(found: &Found, ip: IpAddr) -> String {
    // Without one it is the usual one of these inverters, which is not the usual
    // one of the section.
    let port = port(found).unwrap_or(1502);
    let port = if port == 502 {
        String::new()
    } else {
        format!(", port: {port}")
    };
    let unit = found.details.get("unit");
    let unit = unit.map_or_else(String::new, |unit| format!(", units: {unit}"));
    let name = section_name(found);
    format!("sunspec {name}: {{host: {ip}{port}{unit}}}")
}

/// The section for one device. Its name is behind that of the section, so that
/// there can be one for each device.
fn esphome(found: &Found, ip: IpAddr) -> String {
    let port = other_port(found, 6053).map_or_else(String::new, |port| format!(", port: {port}"));
    let key = if found.details.contains_key("needs_key") {
        format!(", encryption: {{key: {KEY}}}")
    } else {
        String::new()
    };
    let name = section_name(found);
    format!("esphome {name}: {{host: {ip}{port}{key}}}")
}

/// The same for a light strip, of which the address is all there is to write.
fn wled(found: &Found, ip: IpAddr) -> String {
    let port = other_port(found, 80).map_or_else(String::new, |port| format!(":{port}"));
    let name = section_name(found);
    format!("wled {name}: {ip}{port}")
}

/// The same for a monitor for the air.
fn airgradient(found: &Found, ip: IpAddr) -> String {
    let port = other_port(found, 80).map_or_else(String::new, |port| format!(", port: {port}"));
    let name = section_name(found);
    format!("airgradient {name}: {{host: {ip}{port}}}")
}

/// The port of a device, if it is not the `usual` one, which need not be there.
fn other_port(found: &Found, usual: u16) -> Option<u16> {
    port(found).filter(|port| *port != usual)
}

fn port(found: &Found) -> Option<u16> {
    let Place::Network(addresses) = &found.place else {
        return None;
    };
    let port = addresses.first()?.port();
    (port != 0).then_some(port)
}

/// What stands behind the name of a section for this device alone. One without a
/// hardware address goes by its name, which can be anything.
fn section_name(found: &Found) -> String {
    let plain = |c: char| if c.is_alphanumeric() { c } else { '_' };
    found.unique_id.chars().map(plain).collect()
}

/// Stands for the key of a device, which only its owner knows.
const KEY: &str = "KEY";

const BY_COMMAND: [&str; 3] = [
    "to take it in, type `{}` on your hub",
    "gib auf deinem Hub `{}` ein, um es aufzunehmen",
    "evine eklemek için hub'ında `{}` yaz",
];
const BY_A_LINE: [&str; 3] = [
    "to take it in, write `{}` into configuration.yaml on your hub, and start your hub again",
    "schreib `{}` in die Datei configuration.yaml auf deinem Hub und starte ihn neu, um es \
     aufzunehmen",
    "evine eklemek için hub'ındaki configuration.yaml dosyasına `{}` yaz ve hub'ını yeniden başlat",
];
const WITH_A_KEY: [&str; 3] = [
    "to take it in, write `{}` into configuration.yaml on your hub, with the key from the \
     settings of the device in place of KEY, and start your hub again",
    "schreib `{}` in die Datei configuration.yaml auf deinem Hub, mit dem Schlüssel aus den \
     Einstellungen des Geräts anstelle von KEY, und starte ihn neu, um es aufzunehmen",
    "evine eklemek için hub'ındaki configuration.yaml dosyasına `{}` yaz, KEY yerine cihazın \
     ayarlarındaki anahtarı koy ve hub'ını yeniden başlat",
];
const AT_THE_DEVICE: [&str; 3] = [
    "to take it in, open its settings at {} and enter your hub there",
    "öffne seine Einstellungen unter {} und trage dort deinen Hub ein, um es aufzunehmen",
    "evine eklemek için {} adresindeki ayarlarını aç ve oraya hub'ını gir",
];
const BY_A_PAGE: [&str; 3] = [
    "to take it in, do what stands in {}",
    "was zu tun ist, um es aufzunehmen, steht in {}",
    "evine eklemek için yapman gerekenler {} sayfasında yazıyor",
];
const NOT_YET: [&str; 3] = [
    "your hub cannot take it in yet — {} says what it can",
    "dein Hub kann es noch nicht aufnehmen — was er kann, steht in {}",
    "hub'ın onu henüz ekleyemiyor — neler yapabildiği {} sayfasında yazıyor",
];
const ANOTHER_STICK: [&str; 3] = [
    "your hub cannot talk to this one yet — {} says which ones fit",
    "dein Hub kann mit diesem noch nicht sprechen — welche passen, steht in {}",
    "hub'ın bununla henüz konuşamıyor — hangilerinin uyduğu {} sayfasında yazıyor",
];
const ONLY_SEEN: [&str; 3] = [
    "there is nothing to do: your hub only sees it",
    "es ist nichts zu tun: dein Hub sieht es nur",
    "yapılacak bir şey yok: hub'ın onu yalnızca görüyor",
];
const AT_HOME: [&str; 3] = [
    "it is in your home already",
    "es ist schon in deinem Zuhause",
    "zaten evinde",
];
const IGNORED: [&str; 3] = [
    "you did not want it",
    "du wolltest es nicht",
    "onu istemedin",
];

fn sentence(found: &Found, step: &Step, language: Language) -> String {
    let (sentence, value) = match (found.standing, step) {
        (Standing::AtHome, _) => (AT_HOME, ""),
        (Standing::Ignored, _) => (IGNORED, ""),
        (_, Step::Command(command)) => (BY_COMMAND, command.as_str()),
        (_, Step::Line(line)) if line.contains(KEY) => (WITH_A_KEY, line.as_str()),
        (_, Step::Line(line)) => (BY_A_LINE, line.as_str()),
        (_, Step::AtDevice(address)) => (AT_THE_DEVICE, address.as_str()),
        (_, Step::Page(page)) => (BY_A_PAGE, page.as_str()),
        (_, Step::NotYet) if found.details.contains_key("radio") => (ANOTHER_STICK, ZIGBEE),
        (_, Step::NotYet) => (NOT_YET, WHAT_IT_CAN),
        (_, Step::Nothing) => (ONLY_SEEN, ""),
    };
    language.of(sentence).replace(VALUE, value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::TestResult;
    use crate::words::{FinderError, Trouble};
    use std::collections::BTreeMap;
    use std::path::{Path, PathBuf};

    fn found(kind: Kind, addresses: &[&str]) -> Found {
        let addresses = addresses
            .iter()
            .filter_map(|one| one.parse().ok())
            .collect();
        Found {
            id: "1".to_owned(),
            kind,
            name: Some("Hall".to_owned()),
            model: None,
            unique_id: "1".to_owned(),
            place: Place::Network(addresses),
            details: BTreeMap::new(),
            also: Vec::new(),
            standing: Standing::New,
            is_here: true,
        }
    }

    fn todo(kind: Kind, options: &str) -> String {
        let found = found(kind, &["[2001:db8::1]:1", "192.0.2.21:443"]);
        Notice::of(&found, Language::English, options).todo
    }

    #[test]
    fn each_kind_says_what_to_do_next() {
        assert_eq!(
            todo(Kind::HueBridge, ""),
            "to take it in, type `sudo cave-home hue pair 192.0.2.21` on your hub"
        );
        assert_eq!(
            todo(Kind::HueBridge, " --data-dir /srv/home"),
            "to take it in, type `sudo cave-home hue pair 192.0.2.21 --data-dir /srv/home` on \
             your hub"
        );
        assert_eq!(
            todo(Kind::MatterToAdd, ""),
            "to take it in, type `sudo cave-home matter add` on your hub"
        );
        assert_eq!(
            todo(Kind::MatterToAdd, " --data-dir /srv/home"),
            "to take it in, type `sudo cave-home matter add --data-dir /srv/home` on your hub"
        );
        assert_eq!(
            todo(Kind::KnxGateway, ""),
            "to take it in, write `knx: {tunneling: {host: 192.0.2.21}}` into configuration.yaml \
             on your hub, and start your hub again"
        );
        assert_eq!(
            todo(Kind::Tasmota, ""),
            "to take it in, open its settings at http://192.0.2.21 and enter your hub there"
        );
        assert!(todo(Kind::Shelly, "").contains("cannot take it in yet"));
        assert!(todo(Kind::Printer, "").contains("only sees it"));
    }

    #[test]
    fn a_device_with_esphome_has_a_section_of_its_own_and_perhaps_a_key() {
        let mut device = Found {
            unique_id: "02005eaa0003".to_owned(),
            ..found(Kind::EspHome, &["192.0.2.31:6053"])
        };
        let step = |device: &Found| Notice::of(device, Language::English, "").step;
        let expected = "esphome 02005eaa0003: {host: 192.0.2.31}";
        assert_eq!(step(&device), Step::Line(expected.to_owned()));
        device.place = Place::Network(vec![SocketAddr::from(([192, 0, 2, 31], 6054))]);
        device.details = BTreeMap::from([("needs_key".to_owned(), "yes".to_owned())]);
        let expected =
            "esphome 02005eaa0003: {host: 192.0.2.31, port: 6054, encryption: {key: KEY}}";
        assert_eq!(step(&device), Step::Line(expected.to_owned()));
        let todo = Notice::of(&device, Language::English, "").todo;
        assert!(todo.contains("in place of KEY"), "{todo}");
        device.unique_id = "a: #1".to_owned();
        assert!(matches!(step(&device), Step::Line(line) if line.starts_with("esphome a___1: {")));
    }

    /// There can be several, each with a section of its own.
    #[test]
    fn a_light_strip_has_a_section_with_its_address() {
        let mut strip = Found {
            unique_id: "02005eaa0001".to_owned(),
            ..found(Kind::Wled, &["[2001:db8::1]:80", "192.0.2.32:80"])
        };
        let step = |strip: &Found| Notice::of(strip, Language::English, "").step;
        let expected = "wled 02005eaa0001: 192.0.2.32";
        assert_eq!(step(&strip), Step::Line(expected.to_owned()));
        strip.place = Place::Network(vec![SocketAddr::from(([192, 0, 2, 32], 8080))]);
        strip.unique_id = "Shelf: 1".to_owned();
        let expected = "wled Shelf__1: 192.0.2.32:8080";
        assert_eq!(step(&strip), Step::Line(expected.to_owned()));
    }

    #[test]
    fn a_monitor_for_the_air_has_a_section_with_its_address() {
        let mut monitor = Found {
            unique_id: "02005eaa0009".to_owned(),
            ..found(Kind::AirMonitor, &["[2001:db8::1]:80", "192.0.2.50:80"])
        };
        let step = |monitor: &Found| Notice::of(monitor, Language::English, "").step;
        let expected = "airgradient 02005eaa0009: {host: 192.0.2.50}";
        assert_eq!(step(&monitor), Step::Line(expected.to_owned()));
        monitor.place = found(Kind::AirMonitor, &["192.0.2.50:8080"]).place;
        let expected = "airgradient 02005eaa0009: {host: 192.0.2.50, port: 8080}";
        assert_eq!(step(&monitor), Step::Line(expected.to_owned()));
    }

    #[test]
    fn a_stick_with_another_radio_cannot_be_taken_in_yet() {
        for kind in [Kind::ZigbeeStick, Kind::ZigbeeOrThreadStick] {
            let mut stick = Found {
                place: Place::Stick("/dev/ttyUSB0".into()),
                ..found(kind, &[])
            };
            let step = |stick: &Found| Notice::of(stick, Language::English, "").step;
            assert_eq!(step(&stick), Step::Page(ZIGBEE.to_owned()));
            stick.details = BTreeMap::from([("radio".to_owned(), "znp".to_owned())]);
            assert_eq!(step(&stick), Step::NotYet);
            // The page says which ones fit.
            for language in Language::ALL {
                let todo = Notice::of(&stick, language, "").todo;
                assert!(todo.contains(ZIGBEE), "{todo}");
                assert!(!todo.contains(WHAT_IT_CAN), "{todo}");
            }
        }
    }

    #[test]
    fn a_solar_inverter_has_a_section_with_its_port_and_its_number() {
        let mut inverter = Found {
            unique_id: "roof 7".to_owned(),
            ..found(Kind::SolarInverter, &["192.0.2.10:1502"])
        };
        let step = |device: &Found| Notice::of(device, Language::English, "").step;
        let expected = "sunspec roof_7: {host: 192.0.2.10, port: 1502}";
        assert_eq!(step(&inverter), Step::Line(expected.to_owned()));
        inverter.details = BTreeMap::from([("unit".to_owned(), "3".to_owned())]);
        let expected = "sunspec roof_7: {host: 192.0.2.10, port: 1502, units: 3}";
        assert_eq!(step(&inverter), Step::Line(expected.to_owned()));
        // The one that the section has without a word, and none.
        inverter.details.clear();
        for (address, port) in [("192.0.2.10:502", ""), ("192.0.2.10:0", ", port: 1502")] {
            inverter.place = found(Kind::SolarInverter, &[address]).place;
            let expected = format!("sunspec roof_7: {{host: 192.0.2.10{port}}}");
            assert_eq!(step(&inverter), Step::Line(expected));
        }
    }

    #[test]
    fn the_pages_are_there() {
        assert!(todo(Kind::FreeAtHome, "").ends_with("docs/devices/free-at-home.md"));
        assert!(todo(Kind::ZigbeeStick, "").ends_with("docs/devices/zigbee.md"));
        assert!(todo(Kind::RobotVacuum, "").ends_with("docs/devices/robot-vacuums.md"));
        // The console has the cameras and the doorbell.
        for kind in [Kind::UnifiConsole, Kind::UnifiCamera, Kind::UnifiDoorbell] {
            let todo = todo(kind, "");
            assert!(todo.ends_with("docs/devices/unifi.md"), "{todo}");
        }
        for page in [WHAT_IT_CAN, FREE_AT_HOME, ZIGBEE, ROBOT_VACUUMS, UNIFI] {
            let path = page.split_once("/blob/main/").map_or("", |(_, path)| path);
            let repository = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
            assert!(repository.join(path).is_file(), "{page}");
        }
    }

    #[test]
    fn nobody_is_told_to_do_something_about_what_is_at_home_or_not_wanted() {
        for (standing, expected) in [
            (Standing::AtHome, "already"),
            (Standing::Ignored, "did not want"),
        ] {
            let found = Found {
                standing,
                ..found(Kind::HueBridge, &["192.0.2.21:443"])
            };
            let notice = Notice::of(&found, Language::English, "");
            assert_eq!(notice.step, Step::Nothing);
            assert!(notice.todo.contains(expected));
        }
    }

    #[test]
    fn the_place_is_one_that_a_person_can_type() {
        let place = |addresses: &[&str]| {
            let found = found(Kind::HueBridge, addresses);
            Notice::of(&found, Language::English, "")
        };
        let both = place(&["[2001:db8::1]:443", "192.0.2.21:443"]);
        assert_eq!(both.in_short(), "Hue bridge \"Hall\" at 192.0.2.21");
        let only_near = place(&["[fe80::1%3]:443"]);
        assert_eq!(only_near.place.as_deref(), Some("fe80::1%3"));
        // The command takes no such address.
        assert_eq!(only_near.step, Step::NotYet);
        assert_eq!(place(&[]).in_short(), "Hue bridge \"Hall\"");
    }

    #[test]
    fn a_name_has_no_marks_that_our_sentences_have() {
        let named = Found {
            name: Some("Hall\" at `x`".to_owned()),
            ..found(Kind::HueBridge, &["192.0.2.21:443"])
        };
        let short = Notice::of(&named, Language::English, "").in_short();
        assert_eq!(short, "Hue bridge \"Hall' at 'x'\" at 192.0.2.21");
    }

    #[test]
    fn a_program_can_read_it() -> TestResult {
        let found = found(Kind::HueBridge, &["192.0.2.21:443"]);
        let value = serde_json::to_value(Notice::of(&found, Language::German, ""))?;
        assert_eq!(value["kind"], "hue_bridge");
        assert_eq!(value["what"], "Hue Bridge");
        assert_eq!(value["standing"], "new");
        assert_eq!(
            value["step"]["command"],
            "sudo cave-home hue pair 192.0.2.21"
        );
        Ok(())
    }

    /// docs/ui-language.md is the source: whoever changes a sentence there or
    /// here changes it in both.
    #[test]
    fn the_documentation_has_the_same_words_in_three_languages() -> TestResult {
        let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../docs/ui-language.md");
        let documentation = std::fs::read_to_string(path)?;
        let (file, reason) = (PathBuf::from(VALUE), VALUE.to_owned());
        let errors = [
            FinderError::Unreadable {
                path: file.clone(),
                reason: std::io::Error::other(VALUE),
            },
            FinderError::Damaged { path: file.clone() },
            FinderError::NotSaved {
                path: file,
                reason: reason.clone(),
            },
            FinderError::NotThere,
            FinderError::Stopped,
        ];
        let troubles = [
            Trouble::NoNetwork,
            Trouble::NoSuchNetwork {
                network: VALUE.to_owned(),
            },
            Trouble::NetworksUnknown {
                reason: reason.clone(),
            },
            Trouble::CannotListen {
                network: VALUE.to_owned(),
                reason,
            },
            Trouble::TooMany,
        ];
        let in_all = |say: &dyn Fn(Language) -> String| Language::ALL.map(say);
        let sentences = [
            BY_COMMAND,
            BY_A_LINE,
            WITH_A_KEY,
            AT_THE_DEVICE,
            BY_A_PAGE,
            NOT_YET,
            ANOTHER_STICK,
            ONLY_SEEN,
            AT_HOME,
            IGNORED,
        ];
        let rows = Kind::ALL
            .iter()
            .map(|kind| in_all(&|language| kind.name(language).to_owned()))
            .chain(sentences.map(|sentence| sentence.map(str::to_owned)))
            .chain(
                errors
                    .iter()
                    .map(|one| in_all(&|language| one.message(language))),
            )
            .chain(
                troubles
                    .iter()
                    .map(|one| in_all(&|language| one.message(language))),
            );
        for [english, german, turkish] in rows {
            let row = format!("| {turkish} | {english} | {german} |");
            assert!(
                documentation.contains(&row),
                "docs/ui-language.md has no: {row}"
            );
        }
        Ok(())
    }
}
