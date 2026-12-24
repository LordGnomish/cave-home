// SPDX-License-Identifier: Apache-2.0
//! `zigbee:`: a Zigbee stick and the devices in its network. The section has one
//! field, `port`, as `zha` of Home Assistant had it: where the stick is, on this
//! computer or in the network.
//!
//! What a person wants of the network now and then is no setting. It is an order
//! to the home that runs ([`crate::orders`]): to let devices join, to remove one,
//! and to begin a new network where another one is lost with that.

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section};
use crate::log::{log_line, one_line};
use crate::orders::{Say, Taking};
use cave_home_configuration::Expected;
use cave_home_finder::{Kind, Known};
use cave_home_hub::{Home, OwnEntity};
use cave_home_zigbee::home::{PLATFORM, Zigbee, device_of, things_of};
use cave_home_zigbee::mesh::{
    Device, Eui64, Mesh, MeshConfig, MeshError, MeshEvent, MeshStatus, Port, Stage,
};
use cave_home_zigbee::pairing::InstallCode;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::future::{Future, ready};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, OwnedMutexGuard};
use tokio::task::JoinHandle;
use tokio::time::{Instant, interval, sleep, timeout, timeout_at};

/// The section, and to whom the orders go.
const NAME: &str = "zigbee";

/// The word with which a person agrees to a new network.
const AGREED: &str = "--forget-devices";

/// How long devices can join. The network takes 254 seconds at the most.
const OPEN: Duration = Duration::from_secs(240);

/// How long the home may take to make something of a device, or to forget it.
const SOON: Duration = Duration::from_secs(5);

/// How long the stick may take for its last order.
const LAST: Duration = Duration::from_secs(2);

/// How long a device may say nothing after it has joined before that is told.
const SILENCE: Duration = Duration::from_secs(10);

/// How often somebody looks whether it has.
const LOOK: Duration = Duration::from_millis(50);

pub struct ZigbeeStick;

pub struct Running {
    /// Ends first: nobody lets a device join any more.
    orders: Taking,
    zigbee: Zigbee,
    mesh: Mesh,
    /// Tells how it is with the stick.
    watching: JoinHandle<()>,
}

impl Adapter for ZigbeeStick {
    const NAME: &'static str = "your Zigbee stick";
    type Settings = Port;
    type Running = Running;

    fn read(reading: &mut Reading, _: &HomeSettings) -> Option<Port> {
        reading.section(NAME, port)
    }

    fn start(port: &Port, with: &With) -> impl Future<Output = Result<Running, NotNow>> + Send {
        ready(connect(port, with))
    }

    /// A home can have one, so nobody has to add another.
    fn known(_: &Port, _: &Path) -> Vec<Known> {
        let sticks = [Kind::ZigbeeStick, Kind::ZigbeeOrThreadStick].map(|kind| Known {
            kind: Some(kind),
            ..Known::default()
        });
        sticks.into()
    }

    async fn stop(running: Running) {
        drop(running.orders);
        // The stick would let devices join for minutes without the home. If it is
        // not there, that is known at once.
        let _ = timeout(LAST, running.mesh.stop_joining()).await;
        running.watching.abort();
        // It says that it was aborted, which is no news.
        let _ = running.watching.await;
        running.zigbee.stop().await;
        if let Err(error) = running.mesh.stop().await {
            log_line(&error.to_string());
        }
    }
}

/// The stick can be away. That is for the network to tell and to wait for.
fn connect(port: &Port, with: &With) -> Result<Running, NotNow> {
    // Somebody can put a saved copy of a file back while the home runs.
    let mesh = Mesh::start(MeshConfig::new(port.clone(), &with.folder))
        .map_err(|error| NotNow::Later(Some(error.to_string())))?;
    let line = format!("your home connects to your Zigbee stick at {port}");
    log_line(&with.hiding.without_secrets(&line));
    let zigbee = Zigbee::start(with.home.clone(), mesh.clone());
    let watching = tokio::spawn(watch(mesh.clone()));
    let network = Network {
        home: with.home.clone(),
        mesh: mesh.clone(),
        joining: Arc::default(),
    };
    let orders = with.orders.take_for(NAME, move |words, say| {
        let network = network.clone();
        async move { network.follow(&words, &say).await }
    });
    Ok(Running {
        orders,
        zigbee,
        mesh,
        watching,
    })
}

fn port(section: &Section<'_>) -> Option<Port> {
    let node = section.one()?;
    let block = node.block("your Zigbee stick", section.found)?;
    let port = block.needed("port", |node| {
        let expected = || Expected::Said(
            "where your Zigbee stick is, such as `/dev/serial/by-id/…` or `tcp://192.0.2.30:6638`",
        );
        let text = node.to_text().map_err(|_| expected())?.trim();
        let in_the_network = ["tcp://", "socket://"]
            .iter()
            .find_map(|way| text.strip_prefix(way));
        let is_right = in_the_network.map_or_else(
            || text.starts_with('/'),
            |address| {
                let address = address.trim_end_matches('/').rsplit_once(':');
                address.is_some_and(|(host, port)| {
                    !host.is_empty() && port.parse::<u16>().is_ok_and(|port| port > 0)
                })
            },
        );
        is_right.then(|| Port::from_text(text)).ok_or_else(expected)
    });
    block.finish();
    port
}

/// Tells when the network runs. Why it does not, the network says itself.
async fn watch(mesh: Mesh) {
    let mut status = mesh.status();
    let mut line = "your Zigbee network runs";
    loop {
        let runs = |status: &MeshStatus| matches!(status, MeshStatus::Running { .. });
        if status.wait_for(runs).await.is_err() {
            return;
        }
        log_line(line);
        line = "your Zigbee network is there again";
        if status.wait_for(|status| !runs(status)).await.is_err() {
            return;
        }
    }
}

/// What the orders are about.
#[derive(Clone)]
struct Network {
    home: Home,
    mesh: Mesh,
    /// Held by whoever lets devices join: one person at a time.
    joining: Arc<Mutex<()>>,
}

/// How far a device has got that joins.
struct Seen {
    /// Its name, if it has told what it is.
    name: Option<String>,
    since: Instant,
    /// Whether the person has read something about it since then.
    is_told: bool,
    is_ready: bool,
}

impl Seen {
    fn new(name: Option<String>) -> Self {
        Self {
            name,
            since: Instant::now(),
            is_told: false,
            is_ready: false,
        }
    }
}

/// Lets nobody join any more when it is dropped, whatever the reason is.
struct Open {
    mesh: Mesh,
    turn: Option<OwnedMutexGuard<()>>,
}

impl Drop for Open {
    fn drop(&mut self) {
        let (mesh, turn) = (self.mesh.clone(), self.turn.take());
        tokio::spawn(async move {
            // Without a stick nobody can join either.
            let _ = mesh.stop_joining().await;
            // Only now the next one: what they open stays open.
            drop(turn);
        });
    }
}

impl Network {
    async fn follow(&self, words: &[String], say: &Say) -> Result<String, String> {
        let words: Vec<&str> = words.iter().map(String::as_str).collect();
        match *words.as_slice() {
            ["join"] => self.join(None, say).await,
            ["join", code, address] => {
                let address = address.parse().map_err(|_| {
                    "The address of the device is not right: it has 16 digits from 0 to F, and \
                     is on the label next to the code."
                })?;
                let code = InstallCode::from_hex(code).map_err(|_| sentence(&MeshError::Code))?;
                self.join(Some((address, code)), say).await
            }
            ["devices"] => Ok(self.list()),
            ["remove", entity_id] => self.remove(entity_id).await,
            ["new-network"] => Err(format!(
                "A new Zigbee network is for when the old one cannot be used any more: your \
                 stick is broken, or it has the network of another home. All your Zigbee devices \
                 have to join again then, each one by hand. They keep their names and rooms for \
                 30 days.\nIf you want that, add `{AGREED}` to this command. Nothing has been \
                 changed."
            )),
            ["new-network", AGREED] => self.begin_anew().await,
            _ => Err("Your home does not understand this command.".to_owned()),
        }
    }

    /// Why the network does not run, `None` if it does.
    fn trouble(&self) -> Option<String> {
        match &*self.mesh.status().borrow() {
            MeshStatus::Running { .. } => None,
            MeshStatus::Waiting(why) => Some(as_sentence(why)),
            MeshStatus::Starting | MeshStatus::Stopped => Some(sentence(&MeshError::NotReady)),
        }
    }

    /// Waits until the network does not run any more, and says why.
    async fn breaks_down(&self) -> String {
        let mut status = self.mesh.status();
        let runs = |status: &MeshStatus| matches!(status, MeshStatus::Running { .. });
        let _ = status.wait_for(|status| !runs(status)).await;
        self.trouble()
            .unwrap_or_else(|| sentence(&MeshError::NotReady))
    }

    /// Lets devices join, all of them or the one with a code, and tells of each
    /// that does.
    async fn join(&self, only: Option<(Eui64, InstallCode)>, say: &Say) -> Result<String, String> {
        if let Some(why) = self.trouble() {
            return Err(why);
        }
        let turn = timeout(SOON, self.joining.clone().lock_owned()).await;
        let turn = turn.map_err(|_| {
            "Somebody is letting devices join at the moment. Wait until that is over, and try \
             again."
        })?;
        let (known, mut events) = self.mesh.subscribe();
        let known = known
            .into_iter()
            .map(|(device, _)| (device.address, device));
        let known: BTreeMap<Eui64, Device> = known.collect();
        let end = Instant::now() + OPEN;
        let opened = match &only {
            None => self.mesh.permit_join(OPEN).await,
            Some((address, code)) => {
                let (address, code) = (*address, code);
                self.mesh.permit_join_with_code(address, code, OPEN).await
            }
        };
        let _open = Open {
            mesh: self.mesh.clone(),
            turn: Some(turn),
        };
        opened.map_err(|error| sentence(&error))?;
        let minutes = OPEN.as_secs() / 60;
        say.say(if only.is_some() {
            format!(
                "The device with this code can join for {minutes} minutes. Reset it now, as its \
                 manual says, not too far from the stick."
            )
        } else {
            format!(
                "New devices can join for {minutes} minutes. Reset the device now, as its manual \
                 says, not too far from the stick. Press Ctrl-C when all of them are there."
            )
        });
        let mut seen: BTreeMap<Eui64, Seen> = BTreeMap::new();
        let mut look = interval(LOOK);
        loop {
            let event = tokio::select! {
                event = timeout_at(end, events.recv()) => event.ok().flatten(),
                why = self.breaks_down() => return Err(why),
                _ = look.tick() => {
                    tell_of_slow_ones(&mut seen, say);
                    continue;
                }
            };
            let device = match event {
                None => break,
                Some(MeshEvent::Joined(address)) => {
                    // One that the home knows from before is told by its name.
                    let before = seen.get(&address).and_then(|device| device.name.clone());
                    let name = before.or_else(|| known.get(&address).map(called));
                    // Once more, if it was set up before in the same minutes.
                    if seen.get(&address).is_none_or(|device| device.is_ready) {
                        seen.insert(address, Seen::new(name));
                    }
                    continue;
                }
                Some(MeshEvent::Device(device)) => device,
                Some(_) => continue,
            };
            let was_ready = known
                .get(&device.address)
                .is_some_and(|known| known.stage == Stage::Configured);
            if was_ready && !seen.contains_key(&device.address) {
                // It can do something else than before, and has not joined.
                continue;
            }
            let is_ready = device.stage == Stage::Configured;
            let known = seen.entry(device.address);
            let known = known.or_insert_with(|| Seen::new(None));
            if known.is_ready {
                continue;
            }
            if is_ready {
                known.is_ready = true;
                known.name = Some(called(&device));
                say.say(self.found(&device).await);
                let address = device.address;
                if only.as_ref().is_some_and(|(only, _)| *only == address) {
                    break;
                }
            } else if known.name.is_none() {
                *known = Seen::new(Some(called(&device)));
            }
        }
        outcome(&seen)
    }

    /// What there is to say about a device that is set up. The home makes something
    /// of it in the same moment.
    async fn found(&self, device: &Device) -> String {
        let name = called(device);
        let is_there = || !things_of(&self.home, device.address).is_empty();
        if soon(is_there).await {
            let things = things_of(&self.home, device.address);
            format!(
                "{name} has joined. In your home it is:{}",
                self.lines(&things)
            )
        } else {
            format!("{name} has joined. Your home cannot do anything with it yet.")
        }
    }

    /// A line for each of `things`: what it is called in a rule, and its name.
    fn lines(&self, things: &[OwnEntity]) -> String {
        let states = self.home.states();
        let mut lines = String::new();
        for id in things.iter().filter_map(OwnEntity::id) {
            let name = states.get(&id).and_then(|state| {
                let name = state.attributes.get("friendly_name")?.as_str()?;
                Some(one_line(name, 60))
            });
            // Writing to a text does not fail.
            let _ = write!(lines, "\n  {id}   {}", name.unwrap_or_default());
        }
        lines
    }

    fn list(&self) -> String {
        let devices = self.mesh.devices();
        let mut parts = Vec::new();
        parts.extend(self.trouble());
        for (device, is_there) in &devices {
            let how = if !*is_there {
                " — cannot be reached"
            } else if device.stage == Stage::Configured {
                ""
            } else {
                " — still being set up"
            };
            let mut things = self.lines(&things_of(&self.home, device.address));
            if things.is_empty() {
                things = format!("\n  {}   nothing that your home knows", device.address);
            }
            parts.push(format!("{}{how}{things}", called(device)));
        }
        let newcomers = self.mesh.newcomers();
        for address in &newcomers {
            parts.push(format!(
                "A device that has not said yet what it is — bring it closer to the stick and \
                 reset it once more, or remove it\n  {address}"
            ));
        }
        let mut left = self.home.own_entities(PLATFORM);
        left.retain(|own| {
            let address = own.id().and_then(|id| device_of(&self.home, &id));
            address
                .is_some_and(|address| !devices.iter().any(|(device, _)| device.address == address))
        });
        if !left.is_empty() {
            parts.push(format!(
                "Not in the network any more — let them join again, or remove them:{}",
                self.lines(&left)
            ));
        }
        if devices.is_empty() && newcomers.is_empty() && left.is_empty() {
            parts.push(
                "No Zigbee device has joined yet: `cave-home zigbee join` lets one in.".to_owned(),
            );
        }
        parts.join("\n")
    }

    async fn remove(&self, entity_id: &str) -> Result<String, String> {
        let by_address = || {
            let address: Eui64 = entity_id.parse().ok()?;
            let mut devices = self.mesh.devices().into_iter();
            let is_known = devices.any(|(device, _)| device.address == address)
                || self.mesh.newcomers().contains(&address);
            is_known.then_some(address)
        };
        let address = device_of(&self.home, entity_id).or_else(by_address);
        let address = address.ok_or_else(|| {
            format!(
                "`{}` is no Zigbee device of your home: `cave-home zigbee devices` shows them.",
                one_line(entity_id, 60)
            )
        })?;
        let things = self.lines(&things_of(&self.home, address));
        let gone = if things.is_empty() {
            "Your home has forgotten the device.".to_owned()
        } else {
            format!("Your home has forgotten the device. This is gone with it:{things}")
        };
        match self.mesh.remove(address).await {
            Ok(has_heard) => {
                soon(|| things_of(&self.home, address).is_empty()).await;
                Ok(if has_heard {
                    gone
                } else {
                    format!(
                        "{gone}\nThe device itself has not heard that. Reset it, as its manual \
                         says, before you use it somewhere else."
                    )
                })
            }
            // It was in a network before this one.
            Err(MeshError::NoDevice) => {
                for thing in things_of(&self.home, address) {
                    thing.remove().map_err(|error| error.to_string())?;
                }
                Ok(gone)
            }
            Err(error) => Err(sentence(&error)),
        }
    }

    async fn begin_anew(&self) -> Result<String, String> {
        match self.mesh.begin_anew().await {
            Ok(()) => Ok(
                "You have a new Zigbee network. Let each device join again with \
                 `cave-home zigbee join`: it gets its name and its room back."
                    .to_owned(),
            ),
            Err(MeshError::NothingToReplace) => Err(self.trouble().unwrap_or_else(|| {
                "Your Zigbee network runs, and nothing has been changed.".to_owned()
            })),
            Err(error) => Err(self.trouble().unwrap_or_else(|| sentence(&error))),
        }
    }
}

/// Tells of those that take their time, each of them once.
fn tell_of_slow_ones(seen: &mut BTreeMap<Eui64, Seen>, say: &Say) {
    for (address, device) in seen {
        if device.is_ready || device.is_told {
            continue;
        }
        let waited = device.since.elapsed();
        match &device.name {
            Some(name) if waited >= SOON => say.say(format!(
                "{name} has joined, and is still being set up. That can take a few minutes: \
                 press its button now and then if it has a battery."
            )),
            None if waited >= SILENCE => say.say(format!(
                "A device has joined that has not said yet what it is ({address}). If nothing \
                 more comes, bring it closer to the stick and reset it once more."
            )),
            _ => continue,
        }
        device.is_told = true;
    }
}

/// What has come of it when nobody can join any more.
fn outcome(seen: &BTreeMap<Eui64, Seen>) -> Result<String, String> {
    let ready = seen.values().filter(|device| device.is_ready).count();
    let slow = seen.values().filter(|device| !device.is_ready);
    let (slow, silent): (Vec<&Seen>, _) = slow.partition(|device| device.name.is_some());
    let mut said = Vec::new();
    match ready {
        0 => {}
        1 => said.push(
            "One device has joined. Its name and its room are up to you, on the page of your home."
                .to_owned(),
        ),
        count => said.push(format!(
            "{count} devices have joined. Their names and rooms are up to you, on the page of \
             your home."
        )),
    }
    if !slow.is_empty() {
        let names: Vec<&str> = slow
            .iter()
            .filter_map(|device| device.name.as_deref())
            .collect();
        said.push(format!(
            "Still being set up: {}. `cave-home zigbee devices` shows when that is done.",
            names.join(", ")
        ));
    }
    if !silent.is_empty() {
        said.push(
            "A device has joined and has not said what it is: bring it closer to the stick, and \
             reset it once more. `cave-home zigbee devices` shows it."
                .to_owned(),
        );
    }
    if said.is_empty() {
        said.push(
            "No device has joined. Reset it once more, closer to the stick, and try again. \
             `cave-home help zigbee` says what else can help."
                .to_owned(),
        );
    }
    let said = said.join("\n");
    if ready + slow.len() > 0 {
        Ok(said)
    } else {
        Err(said)
    }
}

/// Whether something `is_so` within a moment.
async fn soon(is_so: impl Fn() -> bool) -> bool {
    let end = Instant::now() + SOON;
    while !is_so() {
        if Instant::now() >= end {
            return false;
        }
        sleep(LOOK).await;
    }
    true
}

/// What a device calls itself.
fn called(device: &Device) -> String {
    let words = [&device.manufacturer, &device.model];
    let words: Vec<String> = words
        .into_iter()
        .flatten()
        .map(|word| one_line(word.trim(), 40))
        .filter(|word| !word.is_empty())
        .collect();
    if words.is_empty() {
        format!("A device without a name ({})", device.address)
    } else {
        words.join(" ")
    }
}

/// `error` for somebody who has asked, and not for a line of the log.
fn sentence(error: &MeshError) -> String {
    as_sentence(&error.to_string())
}

fn as_sentence(text: &str) -> String {
    let mut signs = text.chars();
    let first = signs.next().into_iter().flat_map(char::to_uppercase);
    first.chain(signs).chain(['.']).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::{home_with, told};

    fn read(text: &str) -> std::io::Result<(Option<Port>, Vec<String>)> {
        let mut reading = home_with(text)?;
        let port = ZigbeeStick::read(&mut reading, &HomeSettings::default());
        Ok((port, told(reading)))
    }

    #[test]
    fn a_stick_is_at_this_computer_or_in_the_network() -> std::io::Result<()> {
        for (port, expected) in [
            (
                "/dev/serial/by-id/usb-stick",
                Port::from_text("/dev/serial/by-id/usb-stick"),
            ),
            (
                "tcp://192.0.2.30:6638",
                Port::Network {
                    address: "192.0.2.30:6638".to_owned(),
                },
            ),
            (
                "socket://stick.example.com:6638/",
                Port::Network {
                    address: "stick.example.com:6638".to_owned(),
                },
            ),
        ] {
            let (read, told) = read(&format!("zigbee:\n  port: {port}\n"))?;
            assert_eq!(read, Some(expected));
            assert_eq!(told, Vec::<String>::new());
        }
        // A home without a stick.
        assert_eq!(read("")?, (None, Vec::new()));
        Ok(())
    }

    #[test]
    fn a_mistake_is_said_with_its_line() -> std::io::Result<()> {
        for port in [
            "usb",
            "tcp://192.0.2.30",
            "tcp://:6638",
            "tcp://192.0.2.30:0",
            "tcp://192.0.2.30:66380",
            "[]",
            "",
        ] {
            let (read, told) = read(&format!("zigbee:\n  port: {port}\n"))?;
            assert_eq!(read, None, "{port}");
            assert_eq!(told.len(), 1, "{told:?}");
            assert!(told[0].starts_with("line 2: "), "{told:?}");
            assert!(told[0].contains("where your Zigbee stick is"), "{told:?}");
        }
        for text in ["zigbee:\n", "zigbee: {}\n", "zigbee:\n  - port: /dev/a\n"] {
            let (read, told) = read(text)?;
            assert_eq!(read, None, "{text}");
            assert_eq!(told.len(), 1, "{told:?}");
        }
        // It is agreed to once, and is no setting.
        let (read, told) = read("zigbee:\n  port: /dev/a\n  replace_other_network: true\n")?;
        assert_eq!(read, None);
        assert!(told[0].contains("`replace_other_network`"), "{told:?}");
        Ok(())
    }

    #[tokio::test]
    async fn the_end_says_who_has_joined_and_who_has_not_said_what_it_is() {
        let device = |name: Option<&str>, is_ready| Seen {
            is_ready,
            ..Seen::new(name.map(str::to_owned))
        };
        let said = |devices: Vec<Seen>| {
            let numbered = (0..).map(Eui64).zip(devices);
            outcome(&numbered.collect())
        };
        let (door, silent) = (Some("Door"), None);
        let nobody = said(Vec::new());
        assert!(nobody.is_err_and(|said| said.contains("No device has joined")));
        let one = said(vec![device(door, true)]);
        assert!(one.is_ok_and(|said| said.starts_with("One device has joined.")));
        let two = said(vec![device(door, true), device(door, true)]);
        assert!(two.is_ok_and(|said| said.starts_with("2 devices have joined.")));
        let slow = said(vec![device(door, false)]);
        assert!(slow.is_ok_and(|said| said.starts_with("Still being set up: Door.")));
        let mute = said(vec![device(silent, false)]);
        assert!(mute.is_err_and(|said| said.contains("has not said what it is")));
    }

    #[test]
    fn a_line_of_the_log_becomes_a_sentence() {
        assert_eq!(
            sentence(&MeshError::NoDevice),
            "There is no such device in the Zigbee network."
        );
    }
}
