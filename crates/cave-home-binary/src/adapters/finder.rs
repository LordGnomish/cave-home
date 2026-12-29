// SPDX-License-Identifier: Apache-2.0
//! `finder:`: the home looks around for devices that are not in it yet
//! ([`cave_home_finder`]). It needs no section. What it finds is in the log, once
//! for each device, and `cave-home found` shows all of it ([`crate::found`]).
//!
//! ```yaml
//! finder:
//!   interfaces: [eth0]
//! ```
//!
//! looks only there, and `finder: false` ends it. A home that is for this computer
//! alone, because its page is, looks nowhere unless a network is named.

use super::{Adapter, AtHome, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::found::options_for;
use crate::log::log_line;
use cave_home_configuration::{Expected, Value};
use cave_home_finder::{
    Change, Changes, Config, Finder, Found, Interfaces, Kind, Known, Language, Notice,
};
use cave_home_hub::Home;
use std::future::ready;
use std::net::IpAddr;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio::time::{Instant, MissedTickBehavior, interval};

/// The section.
const NAME: &str = "finder";

pub struct LooksAround;

/// How often somebody looks what the home has: a bridge can be paired and a
/// device can sign in at any moment.
const LOOK: Duration = Duration::from_secs(3);

/// What stands in the section.
#[derive(Debug, PartialEq, Eq)]
pub enum Wanted {
    Nothing,
    /// In every network of the home.
    Usual,
    Only(Vec<String>),
}

pub struct Running {
    finder: Arc<Finder>,
    /// Tells of what is new, and ends with the finder.
    telling: JoinHandle<()>,
}

impl Adapter for LooksAround {
    const NAME: &'static str = "the search for new devices";
    type Settings = Wanted;
    /// None for a home that looks nowhere.
    type Running = Option<Running>;

    fn read(reading: &mut Reading, _: &HomeSettings) -> Option<Wanted> {
        match reading.section(NAME, wanted) {
            None => Some(Wanted::Usual),
            Some(Wanted::Nothing) => None,
            wanted => wanted,
        }
    }

    fn start(
        wanted: &Wanted,
        with: &With,
    ) -> impl Future<Output = Result<Self::Running, NotNow>> + Send {
        ready(look_around(wanted, with))
    }

    async fn stop(running: Self::Running) {
        let Some(running) = running else { return };
        running.telling.abort();
        // It says that it was aborted, which is no news.
        let _ = running.telling.await;
        if let Some(finder) = Arc::into_inner(running.finder) {
            finder.stop().await;
        }
    }
}

/// Begin to look, if `wanted` says so.
fn look_around(wanted: &Wanted, with: &With) -> Result<Option<Running>, NotNow> {
    let interfaces = match wanted {
        Wanted::Only(names) => Interfaces::Only(names.clone()),
        Wanted::Usual if !is_for_this_computer(&with.address) => Interfaces::Home,
        _ => return Ok(None),
    };
    let look = Look {
        home: with.home.clone(),
        folder: with.folder.clone(),
        at_home: with.at_home.clone(),
    };
    let known = look.known();
    let config = Config {
        interfaces,
        known: known.clone(),
        ..Config::new(with.folder.clone())
    };
    let finder = Finder::start(config);
    let finder = finder.map_err(|error| NotNow::Later(Some(error.to_string())))?;
    let finder = Arc::new(finder);
    let (_, changes) = finder.watch();
    let telling = tokio::spawn(tell(finder.clone(), changes, look, known));
    Ok(Some(Running { finder, telling }))
}

/// Whether a home with these settings looks around, when its page is at `address`.
pub fn looks(reading: &mut Reading, address: &str) -> bool {
    match LooksAround::read(reading, &HomeSettings::default()) {
        None | Some(Wanted::Nothing) => false,
        Some(Wanted::Usual) => !is_for_this_computer(address),
        Some(Wanted::Only(_)) => true,
    }
}

/// Where the settings in `folder` say that the home does not look around, if they
/// do.
#[must_use]
pub fn where_it_is_off(folder: &Path) -> Option<String> {
    let mut reading = Reading::of(folder);
    let read = reading.section(NAME, |section| {
        let place = section.nodes.first()?.place.to_string();
        Some((wanted(section)?, place))
    });
    let (wanted, place) = read?;
    (wanted == Wanted::Nothing).then_some(place)
}

fn wanted(section: &Section<'_>) -> Option<Wanted> {
    let node = section.one()?;
    match &node.value {
        Value::Nothing => return Some(Wanted::Usual),
        Value::Text { .. } => {
            let read = section.found.value("finder", node, |node| {
                let expected = Expected::Said("`true`, `false` or `interfaces`");
                node.to_bool().map_err(|_| expected)
            });
            return read.map(|is_on| {
                if is_on {
                    Wanted::Usual
                } else {
                    Wanted::Nothing
                }
            });
        }
        _ => {}
    }
    let block = node.block("the search for new devices", section.found)?;
    let names = block.field("interfaces").map(|field| field.value.items());
    let names = names.map(|names| {
        let name = |node: &cave_home_configuration::Node| {
            let name = node.to_text()?.trim().to_owned();
            let expected = Expected::Said("the name of a network of this computer, such as `eth0`");
            (!name.is_empty()).then_some(name).ok_or(expected)
        };
        let names = names.iter();
        let names = names.filter_map(|node| section.found.value("interfaces", node, name));
        names.collect::<Vec<_>>()
    });
    block.finish();
    Some(match names {
        Some(names) if !names.is_empty() => Wanted::Only(names),
        _ => Wanted::Usual,
    })
}

/// Whether `address`, that of the page, is one that only this computer reaches.
fn is_for_this_computer(address: &str) -> bool {
    let address = address.trim();
    address == "localhost"
        || address
            .parse()
            .is_ok_and(|address: IpAddr| address.is_loopback())
}

/// Knows what the home has.
struct Look {
    home: Home,
    folder: PathBuf,
    at_home: AtHome,
}

impl Look {
    fn known(&self) -> Vec<Known> {
        let mut known = self.at_home.now(&self.folder);
        for device in self.home.devices().list() {
            // A robot vacuum that has signed in has no address here. It is called
            // by its own name there, unless somebody has changed that.
            let names = device.identifiers.iter();
            let names = names.filter(|(sort, _)| ["valetudo", "mqtt"].contains(&sort.as_str()));
            known.extend(names.map(|(_, name)| Known {
                kind: Some(Kind::RobotVacuum),
                id: Some(name.clone()),
                ..Known::default()
            }));
            let macs = device.connections.iter();
            for (_, mac) in macs.filter(|(sort, _)| sort == "mac") {
                known.push(Known {
                    id: Some(mac.clone()),
                    ..Known::default()
                });
                // A device with Tasmota only says the last digits of it in the
                // network.
                let digits: String = mac.chars().filter(char::is_ascii_hexdigit).collect();
                // Without them it would stand for all devices with Tasmota.
                if let Some(last) = digits.get(6..).filter(|last| !last.is_empty()) {
                    known.push(Known {
                        kind: Some(Kind::Tasmota),
                        id: Some(last.to_owned()),
                        ..Known::default()
                    });
                }
            }
        }
        known
    }
}

/// How many lines about new devices there are in an hour. One device whose name
/// changes all the time is no reason for more.
const LINES: u32 = 20;
const HOUR: Duration = Duration::from_secs(3600);

/// Whether there may be a line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum May {
    Say,
    SayThatThereIsMore,
    BeQuiet,
}

/// Counts the lines of an hour.
struct Lines {
    begin: Instant,
    count: u32,
}

impl Lines {
    const fn new(begin: Instant) -> Self {
        Self { begin, count: 0 }
    }

    fn next(&mut self, now: Instant) -> May {
        if now.duration_since(self.begin) >= HOUR {
            *self = Self::new(now);
        }
        self.count = self.count.saturating_add(1);
        match self.count {
            ..=LINES => May::Say,
            count if count == LINES + 1 => May::SayThatThereIsMore,
            _ => May::BeQuiet,
        }
    }
}

/// Says in the log what is new, and says to the finder what the home has.
async fn tell(finder: Arc<Finder>, mut changes: Changes, look: Look, mut known: Vec<Known>) {
    let mut again = interval(LOOK);
    again.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let options = options_for(&look.folder);
    let mut lines = Lines::new(Instant::now());
    loop {
        tokio::select! {
            change = changes.next() => match change {
                Some(Change::New(found)) => match lines.next(Instant::now()) {
                    May::Say => log_line(&line(&found, &options)),
                    May::SayThatThereIsMore => log_line(&format!(
                        "there is more that is new at home: `cave-home found{options}` shows it"
                    )),
                    May::BeQuiet => {}
                },
                Some(_) => {}
                None => return,
            },
            _ = again.tick() => {
                let now = look.known();
                if now != known {
                    finder.set_known(now.clone());
                    known = now;
                }
            }
        }
    }
}

/// The line about a new device. The log is in one language.
fn line(found: &Found, options: &str) -> String {
    let notice = Notice::of(found, Language::English, options);
    format!("new at home: {} — {}", notice.in_short(), notice.todo)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};
    use cave_home_hub::{DeviceInfo, HomeConfig, NewEntity};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn read(text: &str) -> std::io::Result<(Option<Wanted>, Vec<String>)> {
        let mut reading = home_with(text)?;
        let wanted = LooksAround::read(&mut reading, &HomeSettings::default());
        Ok((wanted, told(reading)))
    }

    #[test]
    fn a_home_looks_around_unless_somebody_says_no() -> TestResult {
        let only = |names: &[&str]| {
            let names = names.iter().map(|name| (*name).to_owned());
            Some(Wanted::Only(names.collect()))
        };
        for (text, expected) in [
            ("", Some(Wanted::Usual)),
            ("finder:\n", Some(Wanted::Usual)),
            ("finder: true\n", Some(Wanted::Usual)),
            ("finder: false\n", None),
            ("finder: off\n", None),
            ("finder:\n  interfaces: eth0\n", only(&["eth0"])),
            (
                "finder:\n  interfaces: [eth0, wlan0]\n",
                only(&["eth0", "wlan0"]),
            ),
        ] {
            assert_eq!(read(text)?, (expected, Vec::new()), "{text}");
        }
        Ok(())
    }

    #[test]
    fn a_mistake_is_told_and_the_home_looks_around_all_the_same() -> TestResult {
        let (wanted, told) = read("finder: sometimes\n")?;
        assert_eq!(wanted, Some(Wanted::Usual));
        assert_eq!(
            told,
            ["line 1: `finder` needs `true`, `false` or `interfaces`, not `sometimes`"]
        );
        let (_, told) = read("finder:\n  interface: eth0\n")?;
        assert!(told[0].contains("did you mean `interfaces`"), "{told:?}");
        for text in ["zeroconf:\n", "ssdp:\n"] {
            let (_, told) = read(text)?;
            assert!(told[0].contains("stands in `finder`"), "{told:?}");
        }
        Ok(())
    }

    #[test]
    fn there_are_twenty_lines_an_hour_and_one_that_says_so() {
        let begin = Instant::now();
        let mut lines = Lines::new(begin);
        let said = |lines: &mut Lines, second: u64| {
            let now = begin + Duration::from_secs(second);
            (0..50).map(|_| lines.next(now)).collect::<Vec<_>>()
        };
        for hour in 0..2 {
            let said = said(&mut lines, hour * 3600);
            assert_eq!(said[..20], [May::Say; 20]);
            assert_eq!(said[20], May::SayThatThereIsMore);
            assert!(said[21..].iter().all(|may| *may == May::BeQuiet));
        }
        assert_eq!(said(&mut lines, 7199)[0], May::BeQuiet);
    }

    #[test]
    fn a_home_for_this_computer_alone_is_one_whose_page_is() {
        for (address, expected) in [
            ("127.0.0.1", true),
            ("127.1.2.3", true),
            ("::1", true),
            ("localhost", true),
            ("0.0.0.0", false),
            ("192.0.2.1", false),
            ("hub.example.org", false),
        ] {
            assert_eq!(is_for_this_computer(address), expected, "{address}");
        }
    }

    /// The page of a home says so where nobody looks.
    #[test]
    fn somebody_can_ask_whether_a_home_looks_around() -> TestResult {
        for (text, address, expected) in [
            ("", "0.0.0.0", true),
            ("", "127.0.0.1", false),
            ("finder: false\n", "0.0.0.0", false),
            ("finder: {interfaces: [eth0]}\n", "127.0.0.1", true),
        ] {
            let mut reading = home_with(text)?;
            assert_eq!(looks(&mut reading, address), expected, "{text} {address}");
        }
        Ok(())
    }

    /// What an adapter says that it has.
    fn knx() -> Known {
        Known {
            kind: Some(Kind::KnxGateway),
            ..Known::default()
        }
    }

    /// Whichever adapter has brought it: one with this hardware address is there.
    #[tokio::test]
    async fn a_device_that_is_in_the_home_is_nothing_new() -> TestResult {
        let folder = std::env::temp_dir().join(format!("cave-home-look-{}", std::process::id()));
        let home = Home::start(HomeConfig {
            data_dir: folder.clone(),
        })?;
        let at_home = AtHome::default();
        at_home.is_now("KNX", Some(Box::new(|_| vec![knx()])));
        let look = Look {
            home: home.clone(),
            folder: folder.clone(),
            at_home,
        };
        assert_eq!(look.known(), [knx()]);
        // The second one says less than an address has.
        for (number, mac) in ["02:00:5e:aa:00:07", "02:00:5e"].into_iter().enumerate() {
            let number = number.to_string();
            let device = DeviceInfo {
                identifiers: vec![("test".to_owned(), number.clone())],
                connections: vec![("mac".to_owned(), mac.to_owned())],
                ..DeviceInfo::default()
            };
            let entity = NewEntity {
                platform: "test".to_owned(),
                unique_id: number,
                domain: "switch".to_owned(),
                name: "Plug".to_owned(),
                device: Some(device),
            };
            home.add_entity(entity, None)?;
        }
        // A robot that has signed in at the home has no address there.
        let robot = NewEntity {
            platform: "valetudo".to_owned(),
            unique_id: "robot".to_owned(),
            domain: "vacuum".to_owned(),
            name: "Robbie".to_owned(),
            device: Some(DeviceInfo {
                identifiers: vec![("mqtt".to_owned(), "PlainBlueFox".to_owned())],
                ..DeviceInfo::default()
            }),
        };
        home.add_entity(robot, None)?;
        let known = look.known();
        home.stop().await?;
        std::fs::remove_dir_all(&folder)?;
        let with = |kind, id: &str| Known {
            kind,
            id: Some(id.to_owned()),
            ..Known::default()
        };
        assert_eq!(known.len(), 5, "{known:?}");
        for expected in [
            knx(),
            with(None, "02:00:5e"),
            with(None, "02:00:5e:aa:00:07"),
            with(Some(Kind::Tasmota), "aa0007"),
            with(Some(Kind::RobotVacuum), "PlainBlueFox"),
        ] {
            assert!(known.contains(&expected), "{known:?}");
        }
        Ok(())
    }
}
