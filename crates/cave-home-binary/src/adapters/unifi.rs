// SPDX-License-Identifier: Apache-2.0
//! `unifi:`: a `UniFi` console, which knows who is at home by their phones, has a
//! Wi-Fi for the guests, and perhaps cameras and doors
//! ([`cave_home_unifi::home`]).
//!
//! Home Assistant has three integrations for it and asks in dialogues. A field has
//! the name that it has there or had in its files: `host`, `port`, `username`,
//! `password`, `site`, `detection_time` and `block_client` in `unifi`, `api_key` in
//! `unifiprotect`, `api_token` in `unifi_access`. The others are our own.
//!
//! The home has of the console what the section asks for and no more. Nobody is
//! followed whom `phones` does not name.
//!
//! What stands behind `password`, `api_key` and `api_token` is in no message, also
//! if it is wrong. The hardware address of a device is in none either: it tells one
//! person from all others.

use super::{Adapter, NotNow, With, house};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::log_line;
use cave_home_configuration::{Block, Expected, Findings, Node, Value};
use cave_home_energy::Lang;
use cave_home_finder::{Kind, Known};
use cave_home_unifi::home::{
    AccessSettings, Device, FILE_NAME, LONGEST_AWAY_AFTER, Language, MacAddress, NetworkSettings,
    StartError, Unifi, UnifiConfig, forget,
};
use cave_home_unifi::{Credentials, Fingerprint};
use std::future::{Future, ready};
use std::path::Path;
use std::time::Duration;

pub struct Console;

/// What it is, in a message.
const CONSOLE: &str = "your UniFi console";

/// The usual port of its page.
const PORT: u16 = 443;

const NOTHING_TO_DO: &str = "your UniFi console has nothing to do for your home yet; what your \
                             home is to have of it stands in `phones`, `guest_wifi`, \
                             `block_client`, `cameras` and `doors`";

const NO_SIGN_IN: &str = "your UniFi console needs `username` and `password`, or `api_key`";

const TWO_SIGN_INS: &str = "your home signs in either with `username` and `password` or with \
                            `api_key`; take the other out";

const NO_ADDRESS: &str = "`mac` needs the hardware address of the device, such as \
                          `00:00:5E:00:53:01`";

const TWICE: &str = "the device with this `mac` stands there twice; remove one of the two";

const ANY_CERTIFICATE: &str = "`verify_ssl` does nothing here: your home remembers the \
                               certificate of your console and takes no other";

/// What `check-config` says to somebody who wants the doors.
const DOORS_ARE_NEW: &str = "doors with UniFi Access have not been tried with a real one yet; try \
                             yours at an open door before you rely on it";

/// Something in the section is wrong, and a person reads what.
#[derive(Debug)]
struct Told;

impl Adapter for Console {
    const NAME: &'static str = CONSOLE;
    type Settings = UnifiConfig;
    /// `None` in a home that has none any more.
    type Running = Option<Unifi>;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<UnifiConfig> {
        let language = match house::language(home) {
            Lang::De => Language::German,
            Lang::Tr => Language::Turkish,
            Lang::En => Language::English,
        };
        let console = reading.section("unifi", |section| settings(section, language).ok());
        let is_gone = console.is_none() && !reading.is_in_doubt("unifi");
        if is_gone && reading.folder().join(FILE_NAME).is_file() {
            // A home that has had one forgets whom it has followed.
            return Some(no_console());
        }
        console
    }

    fn start(
        settings: &UnifiConfig,
        with: &With,
    ) -> impl Future<Output = Result<Option<Unifi>, NotNow>> + Send {
        ready(connect(settings, with).map_err(|error| match error {
            // Somebody may put the file right while the home runs.
            StartError::Memory { .. } => NotNow::Later(Some(error.to_string())),
            error => NotNow::Never(error.to_string()),
        }))
    }

    /// A home can have one, so nobody has to add another.
    fn known(settings: &UnifiConfig, _: &Path) -> Vec<Known> {
        let console = Known {
            kind: Some(Kind::UnifiConsole),
            ..Known::default()
        };
        let is_there = !settings.address.is_empty();
        is_there.then_some(console).into_iter().collect()
    }

    async fn stop(running: Option<Unifi>) {
        if let Some(running) = running {
            running.stop().await;
        }
    }
}

/// What a home has in its settings that has no console any more: one without an
/// address, which nobody can write.
fn no_console() -> UnifiConfig {
    UnifiConfig {
        network: None,
        protect: false,
        ..UnifiConfig::new("", "", Credentials::api_key(""))
    }
}

fn connect(settings: &UnifiConfig, with: &With) -> Result<Option<Unifi>, StartError> {
    if settings.address.is_empty() {
        return forget(&with.home, &with.folder).map(|()| None);
    }
    let config = UnifiConfig {
        data_dir: with.folder.clone(),
        ..settings.clone()
    };
    let unifi = Unifi::start(config, &with.home)?;
    with.cameras.are(unifi.pictures());
    let line = format!("your home connects to {CONSOLE} at {}", settings.address);
    log_line(&with.hiding.without_secrets(&line));
    Ok(Some(unifi))
}

fn settings(section: &Section<'_>, language: Language) -> Result<UnifiConfig, Told> {
    let (config, has_sign_in) = console(section, language)?;
    let signs_in = config.network.is_some() || config.protect;
    let wrong = if !signs_in && config.access.is_none() {
        NOTHING_TO_DO
    } else if signs_in && !has_sign_in {
        NO_SIGN_IN
    } else {
        return Ok(config);
    };
    let node = section.one().ok_or(Told)?;
    section.found.problem(&node.place, wrong);
    Err(Told)
}

/// The console in the file as it is now, for a person who asks it something. What the
/// home is to have of it does not matter then.
///
/// # Errors
/// What is wrong with the section.
pub fn to_ask(reading: &Reading) -> Result<Option<UnifiConfig>, String> {
    reading.section_now("unifi", |section| {
        let (config, has_sign_in) = console(section, Language::default()).ok()?;
        if !has_sign_in {
            section.found.problem(&section.one()?.place, NO_SIGN_IN);
        }
        Some(config)
    })
}

/// What stands in the section, and whether the home can sign in with it.
fn console(section: &Section<'_>, language: Language) -> Result<(UnifiConfig, bool), Told> {
    let found = section.found;
    let node = section.one().ok_or(Told)?;
    if house::has_nothing(node, "unifi", found) {
        return Err(Told);
    }
    let block = house::block(node, CONSOLE, found).ok_or(Told)?;
    // Everything is read before anything is given up: whoever has made two mistakes
    // reads of both.
    let address = house::address(&block, PORT, found);
    let sign_in = sign_in(&block, found);
    let certificate = certificate(&block);
    let network = network(&block, found);
    let cameras = if_there(&block, "cameras", Node::to_bool);
    let doors = doors(&block, found);
    if let Some(field) = block.field("verify_ssl") {
        found.note(&field.place, ANY_CERTIFICATE);
    }
    block.finish();

    // Without the usual port, as people write it.
    let address = address.ok_or(Told)?.to_string();
    let address = address.strip_suffix(":443").unwrap_or(&address);
    let sign_in = sign_in?;
    let has_sign_in = sign_in.is_some();
    // The doors have a token of their own, and nobody signs in for them alone.
    let sign_in = sign_in.unwrap_or_else(|| Credentials::api_key(""));
    let config = UnifiConfig {
        language,
        certificate,
        network: network?,
        protect: cameras?.unwrap_or_default(),
        access: doors?,
        // The folder is that of the home, when it starts.
        ..UnifiConfig::new("", address, sign_in)
    };
    Ok((config, has_sign_in))
}

/// What `read` makes of the field `name`, `None` if there is none.
fn if_there<T>(
    block: &Block<'_>,
    name: &'static str,
    read: impl FnOnce(&Node) -> Result<T, Expected>,
) -> Result<Option<T>, Told> {
    if block.field(name).is_none() {
        return Ok(None);
    }
    block.take(name, read).map(Some).ok_or(Told)
}

/// How the home signs in, `None` if nothing stands there about it.
fn sign_in(block: &Block<'_>, found: &Findings) -> Result<Option<Credentials>, Told> {
    let has_account = ["username", "password"].map(|name| block.field(name).is_some());
    let has_account = has_account.contains(&true);
    if let (Some(key), true) = (block.field("api_key"), has_account) {
        found.problem(&key.place, TWO_SIGN_INS);
        return Err(Told);
    }
    if has_account {
        let name = block.needed("username", |node| text(node, "the name of an account"));
        let password = block.needed("password", |node| text(node, "a password"));
        let account = name.zip(password).ok_or(Told)?;
        return Ok(Some(Credentials::password(account.0, account.1)));
    }
    let key = if_there(block, "api_key", |node| {
        text(node, "the key of your console")
    });
    Ok(key?.map(|key| Credentials::api_key(key.trim())))
}

/// What the home is to have of the network, `None` if that is nothing.
fn network(block: &Block<'_>, found: &Findings) -> Result<Option<NetworkSettings>, Told> {
    let follow = devices(block, "phones", "a phone", found);
    let pausable = devices(block, "block_client", "a device", found);
    let guest_wifi = if_there(block, "guest_wifi", guests);
    let site = block.take("site", |node| text(node, "the name of a site"));
    let longest = i64::try_from(LONGEST_AWAY_AFTER.as_secs()).unwrap_or(i64::MAX);
    let away_after = block.take("detection_time", |node| node.to_whole(1..=longest));
    let away_after = away_after.and_then(|seconds| u64::try_from(seconds).ok());

    let usual = NetworkSettings::default();
    let settings = NetworkSettings {
        site: site.unwrap_or(usual.site),
        follow: follow?,
        away_after: away_after.map_or(usual.away_after, Duration::from_secs),
        pausable: pausable?,
        guest_wifi: guest_wifi?.flatten(),
    };
    let is_something = !settings.follow.is_empty()
        || !settings.pausable.is_empty()
        || settings.guest_wifi.is_some();
    Ok(is_something.then_some(settings))
}

/// Which Wi-Fi networks for guests have a switch: with `true` those that the
/// console has as such, and names are for others. `None` is none.
fn guests(node: &Node) -> Result<Option<Vec<String>>, Expected> {
    const NEEDS: &str = "`true`, or the name of a Wi-Fi for guests";
    let name = |node: &Node| text(node, NEEDS);
    match (&node.value, node.to_bool()) {
        (Value::List(names), _) => {
            let names: Vec<String> = names.iter().map(name).collect::<Result<_, _>>()?;
            Ok((!names.is_empty()).then_some(names))
        }
        (_, Ok(is_on)) => Ok(is_on.then(Vec::new)),
        _ => Ok(Some(vec![name(node)?])),
    }
}

/// The devices behind `list`, each of which is `what`.
fn devices(
    block: &Block<'_>,
    list: &'static str,
    what: &'static str,
    found: &Findings,
) -> Result<Vec<Device>, Told> {
    let nodes = block
        .field(list)
        .map_or(&[][..], |field| field.value.items());
    let mut devices: Vec<Device> = Vec::new();
    let mut is_right = true;
    for node in nodes {
        let Some(device) = device(node, what, found) else {
            is_right = false;
            continue;
        };
        if devices.iter().any(|one| one.address == device.address) {
            found.problem(&node.place, TWICE);
            is_right = false;
        }
        devices.push(device);
    }
    is_right.then_some(devices).ok_or(Told)
}

fn device(node: &Node, what: &'static str, found: &Findings) -> Option<Device> {
    let block = house::block_like(node, what, "mac: 00:00:5E:00:53:01", found)?;
    let name = block.needed("name", |node| {
        text(node, "what your home is to call it, such as `Ada phone`")
    });
    let address = block.needed("mac", |node| {
        let address = node.to_text().ok().map(str::parse::<MacAddress>);
        Ok((node.place.clone(), address.and_then(Result::ok)))
    });
    let address = address.and_then(|(place, address)| {
        if address.is_none() {
            found.problem(&place, NO_ADDRESS);
        }
        address
    });
    block.finish();
    Some(Device {
        name: name?,
        address: address?,
    })
}

/// How the home reaches the doors, `None` if there are none.
fn doors(block: &Block<'_>, found: &Findings) -> Result<Option<AccessSettings>, Told> {
    let Some(field) = block.field("doors") else {
        return Ok(None);
    };
    let example = "api_token: !secret unifi_doors";
    let block = house::block_like(&field.value, "UniFi Access", example, found).ok_or(Told)?;
    let token = block.needed("api_token", |node| text(node, "the token of UniFi Access"));
    let port = block.take("port", |node| node.to_whole(1..=65_535));
    let certificate = certificate(&block);
    block.finish();
    let usual = AccessSettings::new(token.ok_or(Told)?.trim());
    found.note(&field.place, DOORS_ARE_NEW);
    let port = port.and_then(|port| u16::try_from(port).ok());
    Ok(Some(AccessSettings {
        port: port.unwrap_or(usual.port),
        certificate,
        ..usual
    }))
}

fn certificate(block: &Block<'_>) -> Option<Fingerprint> {
    block.take("certificate", |node| {
        node.to_parsed("the 64 digits and letters that your home has told you")
    })
}

/// The text in `node`, as it is: a password can begin with a space. Only one
/// without anything in it is wrong, so what is told never has a password in it.
fn text(node: &Node, needs: &'static str) -> Result<String, Expected> {
    let text = node.to_text().ok().filter(|text| !text.trim().is_empty());
    text.map(str::to_owned).ok_or(Expected::Said(needs))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const KEY: &str = "host: 192.0.2.1, api_key: 4711";
    const ACCOUNT: &str = "host: 192.0.2.1, username: home, password: 4711";
    const ADA: &str = "{name: Ada phone, mac: 00:00:5E:00:53:01}";

    fn read(section: &str) -> std::io::Result<(Option<UnifiConfig>, Vec<String>)> {
        let mut reading = home_with(&format!("unifi: {section}\n"))?;
        let settings = Console::read(&mut reading, &HomeSettings::default());
        Ok((settings, told(reading)))
    }

    /// The settings in a section that is right. Whoever wants the doors reads that they
    /// are new.
    fn right(section: &str) -> Result<UnifiConfig, Box<dyn std::error::Error>> {
        let (settings, told) = read(section)?;
        let has_doors = section.contains("doors:");
        assert_eq!(told.len(), usize::from(has_doors), "{section}: {told:?}");
        assert!(told.iter().all(|line| line.ends_with(DOORS_ARE_NEW)));
        Ok(settings.ok_or_else(|| format!("nothing: {section}"))?)
    }

    fn device(name: &str, address: &str) -> Result<Device, Box<dyn std::error::Error>> {
        Ok(Device {
            name: name.to_owned(),
            address: address.parse()?,
        })
    }

    #[test]
    fn everything_that_can_be_said_about_a_console() -> TestResult {
        let (of_the_console, of_the_doors) = ("ab".repeat(32), "0c".repeat(32));
        let settings = right(&format!(
            "
  host: 192.0.2.1
  port: 8443
  username: home
  password: 4711
  certificate: {of_the_console}
  site: upstairs
  phones:
    - {ADA}
    - name: Ben's watch
      mac: 00-00-5e-00-53-02
  detection_time: 600
  block_client:
    - {{name: Tablet, mac: 00005E005303}}
  guest_wifi: [Garden, Hall]
  cameras: true
  doors:
    api_token: 4712
    port: 12446
    certificate: {of_the_doors}"
        ))?;
        let expected = UnifiConfig {
            certificate: Some(of_the_console.parse()?),
            network: Some(NetworkSettings {
                site: "upstairs".to_owned(),
                follow: vec![
                    device("Ada phone", "00:00:5e:00:53:01")?,
                    device("Ben's watch", "00:00:5e:00:53:02")?,
                ],
                away_after: Duration::from_secs(600),
                pausable: vec![device("Tablet", "00:00:5e:00:53:03")?],
                guest_wifi: Some(vec!["Garden".to_owned(), "Hall".to_owned()]),
            }),
            protect: true,
            access: Some(AccessSettings {
                port: 12_446,
                certificate: Some(of_the_doors.parse()?),
                ..AccessSettings::new("4712")
            }),
            ..UnifiConfig::new("", "192.0.2.1:8443", Credentials::password("home", "4711"))
        };
        assert_eq!(settings, expected);
        Ok(())
    }

    /// The home has what stands there, and is asked for nothing else.
    #[test]
    fn a_console_can_be_there_for_one_thing() -> TestResult {
        let nothing = UnifiConfig {
            network: None,
            protect: false,
            ..UnifiConfig::new("", "192.0.2.1", Credentials::api_key("4711"))
        };
        let nobody = NetworkSettings {
            guest_wifi: None,
            ..NetworkSettings::default()
        };
        let network = |network| UnifiConfig {
            network: Some(network),
            ..nothing.clone()
        };
        for (more, expected) in [
            (
                "cameras: true",
                UnifiConfig {
                    protect: true,
                    ..nothing.clone()
                },
            ),
            // One of them needs no list, and an address with the usual port is the
            // same one.
            (
                &*format!("port: 443, phones: {ADA}, cameras: false, guest_wifi: off"),
                network(NetworkSettings {
                    follow: vec![device("Ada phone", "00:00:5e:00:53:01")?],
                    ..nobody.clone()
                }),
            ),
            (
                &*format!("block_client: [{ADA}], phones: []"),
                network(NetworkSettings {
                    pausable: vec![device("Ada phone", "00:00:5e:00:53:01")?],
                    ..nobody.clone()
                }),
            ),
            (
                "guest_wifi: true",
                network(NetworkSettings {
                    guest_wifi: Some(Vec::new()),
                    ..nobody.clone()
                }),
            ),
            (
                "guest_wifi: Garden",
                network(NetworkSettings {
                    guest_wifi: Some(vec!["Garden".to_owned()]),
                    ..nobody
                }),
            ),
        ] {
            assert_eq!(right(&format!("{{{KEY}, {more}}}"))?, expected, "{more}");
        }
        // Nobody signs in for the doors.
        let doors = right("{host: 192.0.2.1, doors: {api_token: ' 4712 '}}")?;
        assert_eq!(doors.access, Some(AccessSettings::new("4712")));
        assert_eq!((doors.network, doors.protect), (None, false));
        Ok(())
    }

    #[test]
    fn the_names_are_in_the_language_of_the_home() -> TestResult {
        for (language, expected) in [
            (None, Language::English),
            (Some("de-AT"), Language::German),
            (Some("tr"), Language::Turkish),
        ] {
            let home = HomeSettings {
                language: language.map(str::to_owned),
                ..HomeSettings::default()
            };
            let mut reading = home_with(&format!("unifi: {{{KEY}, cameras: true}}\n"))?;
            let settings = Console::read(&mut reading, &home).ok_or("no console")?;
            assert_eq!(settings.language, expected, "{language:?}");
        }
        Ok(())
    }

    #[test]
    fn a_mistake_is_a_sentence_with_its_line() -> TestResult {
        let certificate = "`certificate` needs the 64 digits and letters that your home has told \
                           you, not `ab`";
        for (section, expected) in [
            (
                "",
                "`host` is missing: the address of the device; if there is none any more, take `unifi:` out",
            ),
            (
                "{cameras: true, api_key: 1}",
                "`host` is missing: the address of the device",
            ),
            ("{host: a}", NOTHING_TO_DO),
            ("{host: a, phones: , cameras: false}", NOTHING_TO_DO),
            ("{host: a, cameras: true}", NO_SIGN_IN),
            (
                "{host: a, username: b, cameras: true}",
                "your UniFi console needs `password`",
            ),
            (
                "{host: a, password: b, cameras: true}",
                "your UniFi console needs `username`",
            ),
            (
                "{host: a, username: b, password: c, api_key: d, cameras: true}",
                TWO_SIGN_INS,
            ),
            (
                "{host: a, api_key: b, cameras: always}",
                "`cameras` needs `true` or `false`, not `always`",
            ),
            (
                "{host: a, api_key: b, cameras: true, certificate: ab}",
                certificate,
            ),
            (
                "{host: a, api_key: b, phones: [{name: c}]}",
                "a phone needs `mac`",
            ),
            (
                "{host: a, api_key: b, block_client: {mac: 00005E005301}}",
                "a device needs `name`",
            ),
            (
                "{host: a, api_key: b, block_client: Tablet}",
                "a device needs fields with a name, a colon and a space, such as `mac: 00:00:5E:00:53:01`",
            ),
            (
                "{host: a, api_key: b, guest_wifi: true, detection_time: 0}",
                "`detection_time` needs a whole number from 1 to 86400, not `0`",
            ),
            (
                "{host: a, doors: {port: 1}}",
                "UniFi Access needs `api_token`",
            ),
            (
                "{host: a, api_key: b, phone: c, cameras: true}",
                "`phone` is not a field of your UniFi console; did you mean `phones`?",
            ),
        ] {
            let (settings, told) = read(section)?;
            assert_eq!(settings, None, "{section}");
            assert_eq!(told, [format!("line 1: {expected}")], "{section}");
        }
        let twice = format!("\n  {KEY}\n  phones:\n    - {ADA}\n    - {ADA}");
        let twice = twice
            .replace(", ", "\n  ")
            .replace("phone\n  mac", "phone, mac");
        assert_eq!(read(&twice)?.1, [format!("line 6: {TWICE}")], "{twice}");
        Ok(())
    }

    /// Somebody who comes from Home Assistant has it there.
    #[test]
    fn a_certificate_of_its_own_making_needs_no_word() -> TestResult {
        let (settings, told) = read(&format!("{{{KEY}, cameras: true, verify_ssl: false}}"))?;
        assert!(settings.is_some());
        assert_eq!(told, [format!("line 1: {ANY_CERTIFICATE}")]);
        Ok(())
    }

    /// Somebody has written it in the wrong place, or half of it. It opens the
    /// house all the same.
    #[test]
    fn what_is_secret_or_tells_who_somebody_is_is_in_no_message() -> TestResult {
        for section in [
            "{host: 192.0.2.1, username: home, password: [hunter-2], cameras: true}",
            "{host: 192.0.2.1, username: home, password: {hunter-2: 1}, cameras: true}",
            "{host: \"home:hunter-2@192.0.2.1\", api_key: 1, cameras: true}",
            "{host: 192.0.2.1, api_key: [hunter-2], cameras: true}",
            "{host: 192.0.2.1, doors: hunter-2}",
            "{host: 192.0.2.1, doors: {api_token: [hunter-2]}}",
            "{host: 192.0.2.1, api_key: 1, phones: [{name: Ada, mac: hunter-2}]}",
            "{host: 192.0.2.1, api_key: 1, phones: [hunter-2]}",
        ] {
            let (settings, told) = read(section)?;
            assert_eq!(settings, None, "{section}");
            assert_eq!(told.len(), 1, "{told:?}");
            assert!(!told.concat().contains("hunter"), "{told:?}");
        }
        for section in [ACCOUNT, KEY] {
            let settings = right(&format!("{{{section}, doors: {{api_token: 4711}}}}"))?;
            let printed = format!("{settings:?}");
            assert!(printed.contains("192.0.2.1"), "{printed}");
            assert!(!printed.contains("4711"), "{printed}");
        }
        Ok(())
    }

    #[test]
    fn a_home_that_has_one_is_not_told_to_add_it() -> TestResult {
        let settings = right(&format!("{{{KEY}, cameras: true}}"))?;
        let known = Console::known(&settings, Path::new("/"));
        assert_eq!(known.len(), 1);
        assert_eq!(known[0].kind, Some(Kind::UnifiConsole));
        Ok(())
    }
}
