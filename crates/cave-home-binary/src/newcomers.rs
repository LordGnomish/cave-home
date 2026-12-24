// SPDX-License-Identifier: Apache-2.0
//! What the finder has found, for the page of the home.
//!
//! The page has words of the home only, so here each [`Kind`] becomes something a
//! family knows, and each step what a person has to do.

use cave_home_finder::{Found, Kind, Language, Notice, Standing, Step, saved};
use cave_home_portal::newcomer::{Needs, NewDevice, Search, Sort};
use std::io;
use std::path::Path;
use std::time::Duration;

/// So long after a start the hub is still looking: devices need some seconds for an
/// answer, and not every question is heard.
const FIRST_LOOK: Duration = Duration::from_secs(20);

/// What is new in the home with its data in `folder`, if it `looks` around at all. It
/// has been running for so long.
///
/// # Errors
/// The list cannot be read, as a sentence for the person at the hub.
pub fn look(folder: &Path, looks: bool, running: Duration) -> io::Result<Search> {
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
    match Notice::of(found, Language::English, "").step {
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
    use cave_home_finder::Place;
    use cave_home_portal::page::Problem;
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
