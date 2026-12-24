// SPDX-License-Identifier: Apache-2.0
//! `mqtt:`: how the devices of the home connect (`server`), and whether those that
//! introduce themselves are in it (`discovery` and `discovery_prefix`), and the locks
//! among them (`locks`).
//!
//! The ports for the devices and the adapter for those that introduce themselves
//! both go by it. It is read once for both: a section that two read is told twice,
//! what one of them knows is a mistake for the other, and it stands twice in the
//! copy of the sections that were all right, where nobody can use it then.
//!
//! Home Assistant has nothing like `server`, because its broker is another program.
//! What it has besides is about a connection that this home does not need, and about
//! things that do not introduce themselves. That is told.

use super::{Reading, Section, all_of};
use cave_home_configuration::{Expected, Node, Value};
use cave_home_tls::Network;

const NAME: &str = "mqtt";
const SERVER: &str = "server";

/// The port for encrypted connections, unless somebody says another one. It is the
/// one registered for that (IANA, `secure-mqtt`).
const ENCRYPTED: u16 = 8883;

/// What the topics of the announcements begin with for everybody who changes
/// nothing.
const USUAL_PREFIX: &str = "homeassistant";

/// What `check-config` says to somebody who wants the locks.
const LOCKS_ARE_NEW: &str = "locks that introduce themselves have not been tried with a real one \
                             yet; try yours at an open door before you rely on it";

/// What else can stand in the section: the connection to the devices
/// (`config_integration.py` of the integration), and each kind of thing.
const UNUSED: [&str; 41] = [
    "alarm_control_panel",
    "binary_sensor",
    "birth_message",
    "broker",
    "button",
    "camera",
    "certificate",
    "client_cert",
    "client_id",
    "client_key",
    "climate",
    "cover",
    "date",
    "datetime",
    "device_tracker",
    "event",
    "fan",
    "humidifier",
    "image",
    "keepalive",
    "lawn_mower",
    "light",
    "lock",
    "notify",
    "number",
    "password",
    "port",
    "protocol",
    "scene",
    "select",
    "sensor",
    "siren",
    "switch",
    "text",
    "time",
    "update",
    "username",
    "vacuum",
    "valve",
    "water_heater",
    "will_message",
];

/// What somebody has written about the devices.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeviceSettings {
    pub encrypted_port: u16,
    pub unencrypted: Unencrypted,
    /// What the topics begin with on which devices introduce themselves. `None` is a
    /// home that does not want any of them.
    pub announced: Option<String>,
    /// Whether the locks among them are in the home. They have not been tried with
    /// what a real one says (ADR-016), so somebody has to ask for them. As long as
    /// nobody has said anything, those stay that the home has from before.
    pub locks: Option<bool>,
}

/// Which devices can connect without encryption.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Unencrypted {
    All,
    /// Those with these addresses.
    From(Vec<Network>),
    None,
}

/// A home without the section has all of them.
impl Default for DeviceSettings {
    fn default() -> Self {
        Self {
            encrypted_port: ENCRYPTED,
            unencrypted: Unencrypted::All,
            announced: Some(USUAL_PREFIX.to_owned()),
            locks: None,
        }
    }
}

impl DeviceSettings {
    /// What the household has written. The first one who asks reads it.
    pub fn read(reading: &mut Reading) -> Self {
        if let Some(known) = &reading.devices {
            return known.clone();
        }
        let read = reading.section(NAME, from_section);
        let mut settings = read.unwrap_or_default();
        if reading.is_in_doubt(NAME) {
            for node in reading.whatever_counts(NAME) {
                settings.keep_out_as(&node);
            }
        }
        reading.devices = Some(settings.clone());
        settings
    }

    /// Who says that somebody is to stay out means it, also next to a slip.
    fn keep_out_as(&mut self, node: &Node) {
        if matches!(node.field("discovery").map(Node::to_bool), Some(Ok(false))) {
            self.announced = None;
        }
        if matches!(node.field("locks").map(Node::to_bool), Some(Ok(false))) {
            self.locks = Some(false);
        }
        let who = node
            .field(SERVER)
            .and_then(|node| node.field("unencrypted"));
        if let Some(Ok(who)) = who.map(unencrypted) {
            if self.unencrypted == Unencrypted::All {
                self.unencrypted = who;
            }
        }
    }

    fn take_server(&mut self, server: &Node, section: &Section<'_>) {
        let Some(block) = server.block("the connections of your devices", section.found) else {
            return;
        };
        let port = block.take("encrypted_port", |node| node.to_whole(1..=65_535));
        if let Some(port) = port.and_then(|port| u16::try_from(port).ok()) {
            self.encrypted_port = port;
        }
        if let Some(who) = block.take("unencrypted", unencrypted) {
            self.unencrypted = who;
        }
        block.finish();
    }
}

fn from_section(section: &Section<'_>) -> Option<DeviceSettings> {
    let mut settings = DeviceSettings::default();
    let node = section.one()?;
    if let Value::List(things) = &node.value {
        // Home Assistant takes the things one after the other as well.
        if !things.is_empty() {
            let what = not_used(&format!("what stands in `{NAME}`"));
            section.found.note(&node.place, what);
        }
        return Some(settings);
    }
    let block = node.block("what there is to say about your devices", section.found)?;
    if let Some(server) = block.field(SERVER) {
        settings.take_server(&server.value, section);
    }
    let is_wanted = block.take("discovery", Node::to_bool).unwrap_or(true);
    let prefix = block.take("discovery_prefix", prefix);
    let prefix = prefix.unwrap_or_else(|| USUAL_PREFIX.to_owned());
    settings.announced = is_wanted.then_some(prefix);
    settings.locks = block.take("locks", Node::to_bool);
    if let Some(field) = block
        .field("locks")
        .filter(|_| settings.locks == Some(true))
    {
        section.found.note(&field.place, LOCKS_ARE_NEW);
    }
    let unused: Vec<_> = UNUSED
        .into_iter()
        .filter_map(|name| block.field(name))
        .collect();
    if let Some(first) = unused.iter().map(|field| &field.place).min() {
        let names: Vec<String> = unused.iter().map(|field| field.name.clone()).collect();
        let names = format!("{} of `{NAME}`", all_of(&names));
        section.found.note(first, not_used(&names));
    }
    block.finish();
    Some(settings)
}

fn not_used(what: &str) -> String {
    format!(
        "{what} is not used: devices sign in to your home themselves, and are in it when they say \
         what they are"
    )
}

/// What the topics begin with: a word, or several with a slash between them.
fn prefix(node: &Node) -> Result<String, Expected> {
    let prefix = node.to_text()?.trim().trim_end_matches('/').to_owned();
    let is_one = !prefix.is_empty() && !prefix.contains(['+', '#', '\0']);
    let expected = Expected::Said("what your devices put in front, such as `homeassistant`");
    is_one.then_some(prefix).ok_or(expected)
}

fn unencrypted(node: &Node) -> Result<Unencrypted, Expected> {
    if let Ok(all) = node.to_bool() {
        return Ok(if all {
            Unencrypted::All
        } else {
            Unencrypted::None
        });
    }
    let what = "`true`, `false` or a list of addresses, such as `[192.0.2.30, 192.0.2.64/28]`";
    let networks = node.items().iter().map(|node| node.to_parsed(what));
    let networks = networks.collect::<Result<Vec<Network>, _>>()?;
    if networks.is_empty() {
        return Err(Expected::Said(what));
    }
    Ok(Unencrypted::From(networks))
}

#[cfg(test)]
mod tests {
    use super::super::COPY_NAME;
    use super::super::testing::{home_of, home_with, told};
    use super::*;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(section: &str) -> std::io::Result<(DeviceSettings, Vec<String>)> {
        let mut reading = home_with(&format!("mqtt: {section}\n"))?;
        let settings = DeviceSettings::read(&mut reading);
        Ok((settings, told(reading)))
    }

    #[test]
    fn the_household_says_who_can_connect_without_encryption() -> TestResult {
        for (fields, port, unencrypted) in [
            ("", 8883, Unencrypted::All),
            ("unencrypted: true", 8883, Unencrypted::All),
            (
                "unencrypted: false, encrypted_port: 8884",
                8884,
                Unencrypted::None,
            ),
            (
                "unencrypted: [192.0.2.30, 192.0.2.64/28]",
                8883,
                Unencrypted::From(vec!["192.0.2.30".parse()?, "192.0.2.64/28".parse()?]),
            ),
        ] {
            let (settings, told) = read(&format!("{{server: {{{fields}}}}}"))?;
            assert_eq!(told, [""; 0]);
            let expected = DeviceSettings {
                encrypted_port: port,
                unencrypted,
                ..DeviceSettings::default()
            };
            assert_eq!(settings, expected);
        }
        Ok(())
    }

    /// Somebody who moves from Home Assistant has devices here.
    #[test]
    fn whatever_else_stands_there_is_told_and_harms_nothing() -> TestResult {
        for (section, count) in [
            ("", 0),
            ("[{sensor: {state_topic: a}}]", 1),
            ("{sensor: [], light: []}", 1),
        ] {
            let (settings, told) = read(section)?;
            assert_eq!(settings, DeviceSettings::default());
            assert_eq!(told.len(), count, "{told:?}");
            assert!(told.iter().all(|line| line.contains("is not used")));
        }
        Ok(())
    }

    #[test]
    fn a_mistake_is_told() -> TestResult {
        for (fields, expected) in [
            (
                "unencrypted: []",
                "`unencrypted` needs `true`, `false` or a list",
            ),
            (
                "unencrypted: [lamp]",
                "`unencrypted` needs `true`, `false` or a list",
            ),
            ("encrypted_port: 0", "`encrypted_port` needs a whole number"),
            ("unencrypte: false", "did you mean `unencrypted`?"),
        ] {
            let (settings, told) = read(&format!("{{server: {{{fields}}}}}"))?;
            assert_eq!(settings, DeviceSettings::default());
            assert_eq!(told.len(), 1, "{told:?}");
            assert!(told[0].contains(expected), "{told:?}");
        }
        Ok(())
    }

    /// They have not been tried with a real one, and somebody who wants them reads that.
    /// One who does not want them any more means it, also next to a slip.
    #[test]
    fn locks_are_there_when_somebody_asks_for_them() -> TestResult {
        let note = format!("line 1: {LOCKS_ARE_NEW}");
        for (section, expected, said) in [
            ("{discovery: true}", None, None),
            ("{locks: false}", Some(false), None),
            ("{locks: true}", Some(true), Some(note)),
        ] {
            let (settings, told) = read(section)?;
            assert_eq!(settings.locks, expected, "{section}");
            assert_eq!(told, Vec::from_iter(said), "{section}");
        }
        let (settings, told) = read("{locks: front}")?;
        assert_eq!(settings.locks, None);
        assert_eq!(told.len(), 1, "{told:?}");
        let (slip, before) = (
            "mqtt: {locks: false, discover: true}\n",
            "mqtt: {locks: true}\n",
        );
        let mut reading = home_of(&[("configuration.yaml", slip), (COPY_NAME, before)])?;
        assert_eq!(DeviceSettings::read(&mut reading).locks, Some(false));
        Ok(())
    }

    /// Two parts of the home go by the section, and it is read once.
    #[test]
    fn both_parts_go_by_one_section() -> TestResult {
        let text = "mqtt:\n  discovery_prefix: house\n  broker: 192.0.2.9\n  server: {unencrypted: false}\n";
        let mut reading = home_with(text)?;
        let settings = DeviceSettings::read(&mut reading);
        assert_eq!(settings.unencrypted, Unencrypted::None);
        assert_eq!(settings.announced.as_deref(), Some("house"));
        assert_eq!(DeviceSettings::read(&mut reading), settings);
        let mut settings = reading.finish();
        assert_eq!(settings.lines().len(), 2, "{:?}", settings.lines());
        let copy = settings.to_keep().sections.unwrap_or_default();
        let names: Vec<&str> = copy.iter().map(|(name, _)| &**name).collect();
        assert_eq!(names, ["mqtt"]);
        Ok(())
    }

    /// A mistake about the one is no reason to let in whom the other keeps out. What
    /// stood there before counts then, and without that what is kept out stays out.
    #[test]
    fn a_slip_lets_nobody_in() -> TestResult {
        let slip = "mqtt: {discover: true, discovery: false, server: {unencrypted: false}}\n";
        let (is, before) = ("configuration.yaml", COPY_NAME);
        let kept = "mqtt: {discovery_prefix: a, server: {encrypted_port: 8884, unencrypted: [192.0.2.30]}}\n";
        let mut reading = home_of(&[(is, slip)])?;
        let settings = DeviceSettings::read(&mut reading);
        assert_eq!(
            (settings.announced, settings.unencrypted),
            (None, Unencrypted::None)
        );
        let mut reading = home_of(&[(is, "mqtt: {server: {encrypted_por: 1}}\n"), (before, kept)])?;
        let settings = DeviceSettings::read(&mut reading);
        assert_eq!(settings.announced.as_deref(), Some("a"));
        assert_eq!(settings.encrypted_port, 8884);
        assert_eq!(
            settings.unencrypted,
            Unencrypted::From(vec!["192.0.2.30".parse()?])
        );
        Ok(())
    }
}
