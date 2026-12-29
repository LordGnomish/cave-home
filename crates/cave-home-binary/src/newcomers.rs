// SPDX-License-Identifier: Apache-2.0
//! What the finder has found, for the page of the home.
//!
//! The page has words of the home only, so here each [`Kind`] becomes something a
//! family knows, and each step what a person has to do.

use crate::adapters::{self, Again, LIGHT_STRIPS};
use crate::configuration;
use cave_home_finder::{Found, Kind, Language, Notice, Place, Standing, Step, saved};
use cave_home_hub::BoxFuture;
use cave_home_hue::home::{PairedBridge, PairingError};
use cave_home_portal::newcomer::{Needs, NewDevice, Search, Sort};
use cave_home_portal::page::Problem;
use cave_home_portal_server::{NewDevices, NotAdded};
use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;
use tokio::sync::Mutex as Turns;
use tokio::task::spawn_blocking;
use tokio::time::Instant;

/// How long the page does not show a device that somebody has just added. The finder
/// takes a few seconds to notice that it is at home.
const JUST_ADDED: Duration = Duration::from_secs(60);

/// What is new in a home that runs, and the way in.
pub struct Newcomers {
    folder: PathBuf,
    /// Whether the home looks around.
    looks: bool,
    /// Since when it runs.
    began: Instant,
    again: Option<Again>,
    /// One after the other.
    turns: Turns<()>,
    /// The ids of those that somebody has just added, and when.
    added: Mutex<Vec<(String, Instant)>>,
}

impl Newcomers {
    pub fn new(folder: PathBuf, looks: bool, again: Option<Again>) -> Self {
        Self {
            folder,
            looks,
            began: Instant::now(),
            again,
            turns: Turns::default(),
            added: Mutex::default(),
        }
    }

    /// For the page.
    pub fn for_the_page(self) -> NewDevices {
        let newcomers = Arc::new(self);
        let looking = newcomers.clone();
        let look = NewDevices::new(move || looking.look());
        look.adding(move |id| newcomers.clone().adding(id))
    }

    fn look(&self) -> io::Result<Search> {
        let mut search = look(&self.folder, self.looks, self.began.elapsed())?;
        if let Search::Found(found) = &mut search {
            let added = self.just_added();
            found.retain(|one| !added.contains(&one.id));
        }
        Ok(search)
    }

    /// The ids of those that somebody has just added.
    fn just_added(&self) -> Vec<String> {
        let mut added = self.added();
        added.retain(|(_, at)| at.elapsed() < JUST_ADDED);
        added.iter().map(|(id, _)| id.clone()).collect()
    }

    fn added(&self) -> MutexGuard<'_, Vec<(String, Instant)>> {
        self.added.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Adds the device `id`. Somebody who closes the page meanwhile does not end it
    /// halfway: the bridge would have given its key to nobody.
    fn adding(self: Arc<Self>, id: String) -> BoxFuture<'static, Result<(), NotAdded>> {
        let added = tokio::spawn(async move { self.add(&id).await });
        Box::pin(async { added.await.unwrap_or_else(|error| Err(of_the_hub(&error))) })
    }

    /// Adds the device `id`, once.
    pub async fn add(&self, id: &str) -> Result<(), NotAdded> {
        let _turn = self.turns.lock().await;
        if self.just_added().iter().any(|one| one == id) {
            // Somebody has pressed twice, or two people have.
            return Ok(());
        }
        let folder = self.folder.clone();
        let found = spawn_blocking(move || saved::list(&folder)).await;
        let found = found.map_err(|error| of_the_hub(&error))?;
        let found = found.map_err(|error| of_the_hub(&error.message(Language::English)))?;
        let mut new = found.into_iter().flatten();
        let device = new.find(|one| one.id == id && one.standing == Standing::New);
        // Somebody else has added it, or it has gone.
        let device = device.ok_or(NotAdded {
            problem: Problem::OldPage,
            reason: None,
        })?;
        match way_in(&device) {
            Some(WayIn::Bridge(address)) => {
                let paired = PairedBridge::pair(&self.folder, &address).await;
                paired.map_err(|error| not_paired(&error))?;
            }
            Some(WayIn::LightStrip(line, address)) => self.light_strip(line, address).await?,
            None => {
                return Err(NotAdded {
                    problem: Problem::NotPossible,
                    reason: None,
                });
            }
        }
        self.added().push((id.to_owned(), Instant::now()));
        Ok(())
    }

    /// Writes the strip in `line` down, and has the home connect to it at `address`.
    async fn light_strip(&self, line: String, address: IpAddr) -> Result<(), NotAdded> {
        let folder = self.folder.clone();
        let part = spawn_blocking(move || {
            configuration::add(&folder, &line)?;
            let part = adapters::read_again(&folder, LIGHT_STRIPS);
            // Something else in the settings may keep it out.
            Ok(part.filter(|part| {
                let mut all = part.known()(&folder).into_iter();
                all.any(|strip| strip.addresses.contains(&address))
            }))
        });
        let part = part.await.map_err(|error| of_the_hub(&error))?;
        let part = part.map_err(|error: io::Error| of_the_hub(&error))?;
        if part.is_none() {
            // The strips that the home has go on as they are.
            let reason = "it stands in added-devices.yaml, and the settings keep it out; \
                          `cave-home check-config` says why";
            return Err(of_the_hub(&reason));
        }
        if let Some(again) = &self.again {
            again.with(LIGHT_STRIPS, part).await;
        }
        Ok(())
    }
}

/// How somebody adds a device on the page.
enum WayIn {
    /// It gives a key to whoever asks at this address, once its button is pressed.
    Bridge(String),
    /// Its line in the file of the devices that were added, and where it is.
    LightStrip(String, IpAddr),
}

/// The way for `found`, `None` if the page has none yet.
fn way_in(found: &Found) -> Option<WayIn> {
    let Place::Network(addresses) = &found.place else {
        return None;
    };
    let address = addresses.iter().find(|one| one.is_ipv4())?;
    match (found.kind, step(found)) {
        (Kind::HueBridge, Step::Command(_)) => Some(WayIn::Bridge(match address {
            one if [0, 443].contains(&one.port()) => one.ip().to_string(),
            one => SocketAddr::to_string(one),
        })),
        (Kind::Wled, Step::Line(line)) => Some(WayIn::LightStrip(line, address.ip())),
        _ => None,
    }
}

fn step(found: &Found) -> Step {
    Notice::of(found, Language::English, "").step
}

fn of_the_hub(reason: &impl ToString) -> NotAdded {
    NotAdded {
        problem: Problem::Hub,
        reason: Some(reason.to_string()),
    }
}

/// What somebody reads when the bridge has given no key.
fn not_paired(error: &PairingError) -> NotAdded {
    let problem = match error {
        PairingError::ButtonNotPressed => {
            return NotAdded {
                problem: Problem::NotPressed,
                reason: None,
            };
        }
        PairingError::NotFound | PairingError::NoAnswer => Problem::SilentDevice,
        PairingError::NotABridge => Problem::NoDevice,
        PairingError::TooOld => Problem::NotPossible,
        PairingError::NotSaved { .. } => Problem::Hub,
    };
    NotAdded {
        problem,
        reason: Some(error.to_string()),
    }
}

/// So long after a start the hub is still looking: devices need some seconds for an
/// answer, and not every question is heard.
const FIRST_LOOK: Duration = Duration::from_secs(20);

/// What is new in the home with its data in `folder`, if it `looks` around at all. It
/// has been running for so long.
///
/// # Errors
/// The list cannot be read, as a sentence for the person at the hub.
fn look(folder: &Path, looks: bool, running: Duration) -> io::Result<Search> {
    if !looks {
        return Ok(Search::Off);
    }
    let found = saved::list(folder);
    let found = found.map_err(|error| io::Error::other(error.message(Language::English)))?;
    let new = found.map(|found| in_order(&found));
    let new = new.filter(|new| !new.is_empty() || running >= FIRST_LOOK);
    Ok(new.map_or(Search::NotYet, Search::Found))
}

/// What is new of `found`: first what somebody can bring in.
fn in_order(found: &[Found]) -> Vec<NewDevice> {
    let mut new: Vec<NewDevice> = found.iter().filter_map(newcomer).collect();
    new.sort_by(|one, other| {
        let place = |of: &NewDevice| (of.needs == Needs::NewerHub, of.sort, of.name.clone());
        place(one).cmp(&place(other))
    });
    new
}

/// `found` for the page, `None` if it is nothing new.
fn newcomer(found: &Found) -> Option<NewDevice> {
    if found.standing != Standing::New || !found.kind.can_be_taken_in() {
        return None;
    }
    Some(NewDevice {
        id: found.id.clone(),
        can_be_added: way_in(found).is_some(),
        sort: sort(found.kind),
        name: found.name.clone().or_else(|| found.model.clone()),
        needs: needs(found),
    })
}

const fn sort(kind: Kind) -> Sort {
    match kind {
        Kind::HueBridge => Sort::HueBridge,
        Kind::Wled => Sort::Lights,
        Kind::FreeAtHome | Kind::KnxGateway => Sort::Building,
        Kind::SolarInverter => Sort::Inverter,
        Kind::RobotVacuum => Sort::RobotVacuum,
        Kind::UnifiDoorbell => Sort::Doorbell,
        Kind::UnifiCamera => Sort::Camera,
        Kind::UnifiConsole | Kind::UnifiNetwork => Sort::NetworkDevice,
        Kind::ZigbeeStick | Kind::ZigbeeOrThreadStick | Kind::ThreadStick | Kind::ZWaveStick => {
            Sort::RadioStick
        }
        // They do not say whether they are a lamp or a socket.
        _ => Sort::Device,
    }
}

fn needs(found: &Found) -> Needs {
    match step(found) {
        Step::NotYet | Step::Nothing => Needs::NewerHub,
        Step::AtDevice(address) => Needs::ItsSettings(address),
        // The other one with a command is a bridge, which has a button.
        Step::Command(_) if found.kind == Kind::MatterToAdd => Needs::Code,
        Step::Command(_) => Needs::Button,
        Step::Line(_) if found.details.contains_key("needs_key") => Needs::Key,
        Step::Line(_) => Needs::Nothing,
        Step::Page(_) => match found.kind {
            Kind::FreeAtHome | Kind::UnifiConsole | Kind::UnifiCamera | Kind::UnifiDoorbell => {
                Needs::SignIn
            }
            _ => Needs::Nothing,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    fn found(kind: Kind) -> Found {
        Found {
            id: "one".to_owned(),
            kind,
            name: Some("Hall".to_owned()),
            model: Some("Ding".to_owned()),
            unique_id: "02005eaa0001".to_owned(),
            place: Place::Network("192.0.2.31:80".parse().into_iter().collect()),
            standing: Standing::New,
            details: BTreeMap::new(),
            also: Vec::new(),
            is_here: true,
        }
    }

    #[test]
    fn each_kind_says_what_somebody_has_to_do() -> TestResult {
        for (kind, sort, needs) in [
            (Kind::HueBridge, Sort::HueBridge, Needs::Button),
            (Kind::Wled, Sort::Lights, Needs::Nothing),
            (Kind::EspHome, Sort::Device, Needs::Nothing),
            (
                Kind::Tasmota,
                Sort::Device,
                Needs::ItsSettings("http://192.0.2.31".to_owned()),
            ),
            (Kind::FreeAtHome, Sort::Building, Needs::SignIn),
            (Kind::KnxGateway, Sort::Building, Needs::Nothing),
            (Kind::SolarInverter, Sort::Inverter, Needs::Nothing),
            (Kind::RobotVacuum, Sort::RobotVacuum, Needs::Nothing),
            (Kind::UnifiConsole, Sort::NetworkDevice, Needs::SignIn),
            (Kind::UnifiCamera, Sort::Camera, Needs::SignIn),
            (Kind::UnifiDoorbell, Sort::Doorbell, Needs::SignIn),
            (Kind::ZigbeeStick, Sort::RadioStick, Needs::Nothing),
            (Kind::MatterToAdd, Sort::Device, Needs::Code),
            (Kind::Shelly, Sort::Device, Needs::NewerHub),
        ] {
            let device = newcomer(&found(kind)).ok_or("not shown")?;
            assert_eq!((device.sort, device.needs), (sort, needs), "{kind:?}");
            assert_eq!(device.name.as_deref(), Some("Hall"));
            // For the others somebody needs the command still.
            let is_one = matches!(kind, Kind::HueBridge | Kind::Wled);
            assert_eq!(device.can_be_added, is_one, "{kind:?}");
            assert_eq!(device.id, "one");
        }
        let mut board = found(Kind::EspHome);
        board
            .details
            .insert("needs_key".to_owned(), "yes".to_owned());
        assert_eq!(newcomer(&board).ok_or("not shown")?.needs, Needs::Key);
        Ok(())
    }

    /// The adapters take an address of IPv4, as the command says as well.
    #[test]
    fn a_device_without_such_an_address_has_no_button() -> TestResult {
        for kind in [Kind::HueBridge, Kind::Wled] {
            let mut device = found(kind);
            device.place = Place::Network("[2001:db8::1]:80".parse().into_iter().collect());
            let device = newcomer(&device).ok_or("not shown")?;
            assert!(!device.can_be_added, "{kind:?}");
        }
        Ok(())
    }

    /// Somebody has written into the file as well, and one of its lines is wrong: then
    /// the strip is not in the home, and nobody is told that it is.
    #[tokio::test]
    async fn a_strip_that_the_settings_keep_out_was_not_added() -> TestResult {
        let name = format!("cave-home-kept-out-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&folder)?;
        let found = r#"{"version": 1, "found": [{"id": "wled:1", "kind": "wled",
            "name": null, "model": null, "unique_id": "1",
            "place": {"network": ["192.0.2.32:80"]}, "ids": ["service:1"]}]}"#;
        std::fs::write(folder.join("found-devices.json"), found)?;
        std::fs::write(folder.join("added-devices.yaml"), "wled a: 192.0.2.30/x\n")?;
        let home = Newcomers::new(folder.clone(), true, None);
        let kept_out = home.add("wled:1").await;
        let gone = home.add("wled:2").await;
        std::fs::remove_dir_all(&folder)?;
        let kept_out = kept_out.err().ok_or("it was added")?;
        assert_eq!(kept_out.problem, Problem::Hub);
        assert!(kept_out.reason.unwrap_or_default().contains("check-config"));
        let gone = gone.err().ok_or("it was added")?;
        assert_eq!(gone.problem, Problem::OldPage);
        Ok(())
    }

    /// Every bridge is at 443, so that needs no word.
    #[test]
    fn a_bridge_is_asked_where_it_was_found() {
        for (place, expected) in [
            ("192.0.2.31:443", "192.0.2.31"),
            ("192.0.2.31:0", "192.0.2.31"),
            ("192.0.2.31:8443", "192.0.2.31:8443"),
        ] {
            let mut bridge = found(Kind::HueBridge);
            bridge.place = Place::Network(place.parse().into_iter().collect());
            let way = way_in(&bridge);
            assert!(matches!(way, Some(WayIn::Bridge(way)) if way == expected));
        }
    }

    /// A request can have any id in it, and what is at home is not added once more. A
    /// strip that says several addresses has the one that is in its line.
    #[tokio::test]
    async fn only_what_is_new_is_added() -> TestResult {
        let name = format!("cave-home-only-new-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&folder)?;
        let found = r#"{"version": 1, "found": [
            {"id": "wled:1", "kind": "wled", "name": null, "model": null, "unique_id": "1",
             "place": {"network": ["[2001:db8::1]:80", "192.0.2.32:80"]}, "ids": ["service:1"]},
            {"id": "wled:2", "kind": "wled", "name": null, "model": null, "unique_id": "2",
             "place": {"network": ["192.0.2.33:80"]}, "ids": ["service:2"],
             "standing": "at_home"}]}"#;
        std::fs::write(folder.join("found-devices.json"), found)?;
        let home = Newcomers::new(folder.clone(), true, None);
        let at_home = home.add("wled:2").await;
        let new = home.add("wled:1").await;
        let shown = home.look();
        // The finder has had time to notice it, and in this test there is none.
        tokio::time::pause();
        tokio::time::advance(JUST_ADDED).await;
        let shown_later = home.look();
        let written = std::fs::read_to_string(folder.join("added-devices.yaml"));
        std::fs::remove_dir_all(&folder)?;
        let problem = at_home.err().map(|refused| refused.problem);
        assert_eq!(problem, Some(Problem::OldPage));
        assert_eq!(new, Ok(()));
        assert_eq!(shown?, Search::Found(Vec::new()));
        assert_ne!(shown_later?, Search::Found(Vec::new()));
        let written = written?;
        assert!(written.ends_with("\nwled 1: 192.0.2.32\n"), "{written}");
        assert!(!written.contains("192.0.2.33"), "{written}");
        Ok(())
    }

    /// Whatever goes wrong with a bridge, somebody reads what helps.
    #[test]
    fn what_a_bridge_says_is_said_on_the_page() {
        for (error, problem) in [
            (PairingError::ButtonNotPressed, Problem::NotPressed),
            (PairingError::NotFound, Problem::SilentDevice),
            (PairingError::NoAnswer, Problem::SilentDevice),
            (PairingError::NotABridge, Problem::NoDevice),
            (PairingError::TooOld, Problem::NotPossible),
            (
                PairingError::NotSaved {
                    reason: io::Error::other("the disk is full"),
                },
                Problem::Hub,
            ),
        ] {
            let told = not_paired(&error);
            assert_eq!(told.problem, problem, "{error:?}");
            // That a button has not been pressed is nothing for the log.
            assert_eq!(told.reason.is_none(), problem == Problem::NotPressed);
        }
    }

    /// A kind that is new in the finder is on the page as well, or belongs to
    /// those that the home only sees.
    #[test]
    fn whatever_a_home_can_take_in_is_shown() {
        for kind in Kind::ALL {
            let is_shown = newcomer(&found(kind)).is_some();
            assert_eq!(is_shown, kind.can_be_taken_in(), "{kind:?}");
        }
    }

    #[test]
    fn what_is_at_home_or_not_wanted_is_not_new() {
        for standing in [Standing::AtHome, Standing::Ignored] {
            let bridge = Found {
                standing,
                ..found(Kind::HueBridge)
            };
            assert_eq!(newcomer(&bridge), None);
        }
    }

    #[test]
    fn a_device_without_a_name_is_told_by_its_model() -> TestResult {
        let mut bridge = found(Kind::HueBridge);
        bridge.name = None;
        let name = |bridge: &Found| newcomer(bridge).ok_or("not shown").map(|one| one.name);
        assert_eq!(name(&bridge)?.as_deref(), Some("Ding"));
        bridge.model = None;
        assert_eq!(name(&bridge)?, None);
        Ok(())
    }

    /// What somebody can bring in comes before what has to wait.
    #[test]
    fn what_can_be_added_comes_first() {
        let kinds = [Kind::Shelly, Kind::Wled, Kind::HueBridge];
        let sorts: Vec<Sort> = in_order(&kinds.map(found))
            .into_iter()
            .map(|one| one.sort)
            .collect();
        assert_eq!(sorts, [Sort::HueBridge, Sort::Lights, Sort::Device]);
    }

    #[test]
    fn a_search_that_has_not_begun_is_told_from_one_that_is_off() -> TestResult {
        let name = format!("cave-home-newcomers-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&folder)?;
        let long = FIRST_LOOK;
        let before = look(&folder, true, long);
        let off = look(&folder, false, long);
        let file = folder.join("found-devices.json");
        std::fs::write(&file, r#"{"version": 1, "found": []}"#)?;
        // The list is there a second after the start, and the answers are not.
        let at_the_start = look(&folder, true, FIRST_LOOK / 2);
        let after = look(&folder, true, long);
        // What was found before it was switched off can be long gone.
        let off_again = look(&folder, false, long);
        std::fs::write(&file, "{")?;
        let damaged = look(&folder, true, long);
        std::fs::remove_dir_all(&folder)?;
        assert_eq!(before?, Search::NotYet);
        assert_eq!(off?, Search::Off);
        assert_eq!(at_the_start?, Search::NotYet);
        assert_eq!(after?, Search::Found(Vec::new()));
        assert_eq!(off_again?, Search::Off);
        assert!(damaged.is_err());
        Ok(())
    }
}
