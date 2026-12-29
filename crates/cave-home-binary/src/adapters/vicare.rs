// SPDX-License-Identifier: Apache-2.0
//! `vicare:`: the heat pump of the house, by way of its maker, Viessmann Climate
//! Solutions ([`cave_home_hvac::home`]). What stands there is in
//! `docs/devices/heat-pump.md`.
//!
//! Home Assistant had a section of this name and asks on a page today. Its
//! `client_id` and `scan_interval` are the same here; `username` and `password`
//! are not needed any more: somebody signs in once, with
//! `cave-home vicare sign-in`.
//!
//! The adapter writes nothing to the heat pump at its start, except for the way
//! back from extra heat that is over. How often it asks, and what it does when the
//! maker refuses, is in the crate.

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading, Section, no_home_in};
use crate::log::log_line;
use cave_home_configuration::{Block, Expected, Node};
use cave_home_hub::Home;
use cave_home_hvac::Lang;
use cave_home_hvac::home::{
    ExtraHeat, HeatPumpConfig, HeatPumps, MakerSettings, NoMaker, NotStarted, Servers, SignedIn,
    is_left_warmer,
};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::oneshot;
use tokio::task::JoinHandle;
use tokio::time::sleep;

pub struct HeatPump;

/// The name of the section.
const SECTION: &str = "vicare";

/// The field in it with which somebody agrees that the maker is asked.
const AGREED: &str = "data_goes_to_the_maker";

/// Before it is started again when it has ended by itself. The next pause is twice
/// as long.
const FIRST_PAUSE: Duration = Duration::from_secs(10);
const LONGEST_PAUSE: Duration = Duration::from_secs(60 * 60);

/// What Home Assistant had there as well.
const UNUSED: [&str; 5] = ["circuit", "heating_type", "name", "password", "username"];

#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    maker: MakerSettings,
    extra_heat: ExtraHeat,
    language: Lang,
}

pub struct Running {
    stop: oneshot::Sender<()>,
    looking_after: JoinHandle<()>,
}

impl Adapter for HeatPump {
    const NAME: &'static str = "your heat pump";
    type Settings = Settings;
    type Running = Running;

    fn read(reading: &mut Reading, home: &HomeSettings) -> Option<Settings> {
        let language = home.language.as_deref().unwrap_or_default();
        let language = language.split(['-', '_']).next().unwrap_or_default();
        let language = match language.to_ascii_lowercase().as_str() {
            "de" => Lang::De,
            "tr" => Lang::Tr,
            _ => Lang::En,
        };
        // A no counts at the next start, whatever is wrong with the rest.
        if reading.has(SECTION) && !reading.says_yes(SECTION, AGREED) {
            let mut why = NoMaker::NobodyAgreed.to_string();
            if is_left_warmer(reading.folder(), now()) {
                why.push_str(
                    ". Extra heat was on, and your home does not end it: set the hot water as \
                     you want it at the heat pump",
                );
            }
            reading.without(SECTION, &why);
            return None;
        }
        reading.section(SECTION, |section| settings(section, language))
    }

    async fn start(settings: &Settings, with: &With) -> Result<Running, NotNow> {
        let (settings, folder, home) = (settings.clone(), with.folder.clone(), with.home.clone());
        let running = start(&settings, &folder, &home).await?;
        log_line("your home asks the maker of your heat pump how it is");
        let (stop, stopped) = oneshot::channel();
        let looking_after = tokio::spawn(look_after(running, settings, folder, home, stopped));
        Ok(Running {
            stop,
            looking_after,
        })
    }

    async fn stop(running: Running) {
        let _ = running.stop.send(());
        // If something went wrong in it, the log says so already.
        let _ = running.looking_after.await;
    }

    fn advice(settings: &Settings, folder: &Path) -> Option<String> {
        (settings.maker.signed_in(folder) == SignedIn::Ended).then(|| {
            "your home is not signed in with the maker of your heat pump any more — sign in again \
             with `sudo cave-home vicare sign-in`"
                .to_owned()
        })
    }
}

/// In seconds since 1970, by the clock of this computer.
fn now() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.map_or(0, |since| {
        i64::try_from(since.as_secs()).unwrap_or(i64::MAX)
    })
}

async fn start(settings: &Settings, folder: &Path, home: &Home) -> Result<HeatPumps, NotNow> {
    let config = HeatPumpConfig {
        language: settings.language,
        maker: Some(settings.maker.clone()),
        extra_heat: settings.extra_heat,
        ..HeatPumpConfig::new(folder)
    };
    let started = HeatPumps::start(config, home).await;
    started.map_err(|error| match error {
        // Somebody may put the file right while the home runs.
        NotStarted::WayBack { .. } => NotNow::Later(Some(error.to_string())),
        error => NotNow::Never(error.to_string()),
    })
}

/// Has the heat pump looked after until somebody says `stop`, also if that ends by
/// itself: then it begins again, with pauses that grow.
async fn look_after(
    mut running: HeatPumps,
    settings: Settings,
    folder: PathBuf,
    home: Home,
    mut stop: oneshot::Receiver<()>,
) {
    let mut pause = FIRST_PAUSE;
    loop {
        let has_ended = tokio::select! {
            _ = &mut stop => false,
            () = running.ended() => true,
        };
        running.stop().await;
        if !has_ended {
            return;
        }
        let mut told = None;
        running = loop {
            tokio::select! {
                _ = &mut stop => return,
                () = sleep(pause) => pause = (pause * 2).min(LONGEST_PAUSE),
            }
            match start(&settings, &folder, &home).await {
                Ok(running) => {
                    log_line("your home looks after your heat pump again");
                    break running;
                }
                Err(NotNow::Later(why)) => {
                    if let Some(why) = why.filter(|why| told.as_ref() != Some(why)) {
                        log_line(&format!("your home does without your heat pump now: {why}"));
                        told = Some(why);
                    }
                }
                Err(NotNow::Never(why)) => {
                    log_line(&format!(
                        "your home does without your heat pump until its next start: {why}"
                    ));
                    return;
                }
            }
        };
    }
}

/// The account with the maker that the settings in `folder` have.
///
/// # Errors
/// There is none, and this is what to do about it.
pub fn account(folder: &Path) -> Result<MakerSettings, String> {
    let mut reading = settings_in(folder)?;
    let settings = HeatPump::read(&mut reading, &HomeSettings::default());
    if let Some(settings) = settings {
        return Ok(settings.maker);
    }
    Err(if reading.is_in_doubt(SECTION) {
        "There is a mistake in the settings of your home. `sudo cave-home check-config` says what \
         to correct."
            .to_owned()
    } else if reading.has(SECTION) {
        format!("Nobody is signed in: {}.", NoMaker::NobodyAgreed)
    } else {
        "The settings of your home do not say anything about your heat pump yet: write `vicare:` \
         with your `client_id` into configuration.yaml first."
            .to_owned()
    })
}

/// Forgets every sign-in that the home in `folder` can have, whatever is wrong with
/// its settings, or missing there.
///
/// # Errors
/// A file cannot be removed, and this is what to do about it.
pub fn forget_the_account(folder: &Path) -> Result<(), String> {
    let reading = settings_in(folder)?;
    let files = reading.whatever_counts(SECTION);
    let files = files.iter().filter_map(|node| node.field("token_file"));
    let files = files.filter_map(|node| Some(PathBuf::from(node.to_text().ok()?.trim())));
    let mut maker = MakerSettings::new("");
    let mut forgotten = Ok(());
    for file in files.map(Some).chain([None]) {
        maker.token_file = file.filter(|file| !file.as_os_str().is_empty());
        // One that stays is no reason for the others to stay.
        let this_one = maker.sign_out(folder);
        forgotten = forgotten.and(this_one);
    }
    forgotten.map_err(|error| match error.kind() {
        ErrorKind::PermissionDenied => for_its_user(folder),
        ErrorKind::InvalidData => {
            "The `token_file` in the settings of your home is no sign-in, and stays as it is. \
                 Look at its name."
                .to_owned()
        }
        _ => format!("The file with the sign-in cannot be removed: {error}."),
    })
}

/// The settings of the home in `folder`, if there is one that this user can see.
fn settings_in(folder: &Path) -> Result<Reading, String> {
    let found = std::fs::read_dir(folder).map_err(|error| error.kind());
    match found {
        Err(ErrorKind::PermissionDenied) => return Err(for_its_user(folder)),
        Err(ErrorKind::NotFound | ErrorKind::NotADirectory) => return Err(no_home_in(folder)),
        _ => {}
    }
    Ok(Reading::of(folder))
}

/// What a person reads who has to put `sudo` in front.
pub fn for_its_user(folder: &Path) -> String {
    format!(
        "The files in `{}` are for the user your home runs as: put `sudo` in front of this \
         command.",
        folder.display()
    )
}

fn settings(section: &Section<'_>, language: Lang) -> Option<Settings> {
    let node = section.one()?;
    let block = node.block("your heat pump", section.found)?;
    let client = block.needed("client_id", |node| {
        not_empty(node, "the id from the maker's page for developers")
    });
    let agreed = block.take(AGREED, Node::to_bool);
    let every = block.take("scan_interval", |node| node.to_whole(60..=3600));
    let redirect = block.take("redirect_uri", |node| {
        let expected = "the address that you have written on the maker's page for developers";
        not_empty(node, expected)
    });
    let token_file = block.take("token_file", |node| not_empty(node, "the name of a file"));
    let servers = servers(&block, section);
    let extra_heat = extra_heat(&block, section);
    block.unused(&UNUSED);
    block.finish();
    let mut maker = MakerSettings::new(client?);
    maker.data_goes_to_the_maker = agreed.unwrap_or(false);
    maker.servers = servers;
    maker.token_file = token_file.map(PathBuf::from);
    if let Some(every) = every.and_then(|every| u32::try_from(every).ok()) {
        maker.every_seconds = every;
    }
    if let Some(redirect) = redirect {
        maker.redirect = redirect;
    }
    if let Err(why) = maker.check() {
        section.found.problem(&node.place, why.to_string());
        return None;
    }
    Some(Settings {
        maker,
        extra_heat,
        language,
    })
}

/// The text in `node` without the spaces around it.
fn not_empty(node: &Node, expected: &'static str) -> Result<String, Expected> {
    let text = node.to_text().map(str::trim).unwrap_or_default();
    let is_one = !text.is_empty();
    is_one
        .then(|| text.to_owned())
        .ok_or(Expected::Said(expected))
}

/// Where the maker is, for the day on which it moves.
fn servers(block: &Block<'_>, section: &Section<'_>) -> Servers {
    let mut servers = Servers::default();
    let field = block.field("servers");
    let own = field.and_then(|field| field.value.block("`servers`", section.found));
    if let Some(own) = own {
        for (name, address) in [
            ("authorize", &mut servers.authorize),
            ("token", &mut servers.token),
            ("api", &mut servers.api),
        ] {
            let known = own.take(name, |node| not_empty(node, "an address"));
            *address = known.unwrap_or_else(|| std::mem::take(address));
        }
        own.finish();
    }
    servers
}

/// How much more heat there is when the sun shines, and for how long.
fn extra_heat(block: &Block<'_>, section: &Section<'_>) -> ExtraHeat {
    let mut extra_heat = ExtraHeat::default();
    let field = block.field("extra_heat");
    let own = field.and_then(|field| field.value.block("`extra_heat`", section.found));
    if let Some(own) = own {
        let degrees = |node: &Node, most: f64, expected| {
            let degrees = node.to_number().ok();
            let degrees = degrees.filter(|degrees| (0.0..=most).contains(degrees));
            degrees.ok_or(Expected::Said(expected))
        };
        let minutes = own.take("minutes", |node| node.to_whole(1..=24 * 60));
        if let Some(minutes) = minutes.and_then(|minutes| u32::try_from(minutes).ok()) {
            extra_heat.minutes = minutes;
        }
        if let Some(by) = own.take("hot_water_by", |node| {
            degrees(node, 50.0, "a number of degrees from 0 to 50")
        }) {
            extra_heat.hot_water_by = by;
        }
        if let Some(by) = own.take("rooms_by", |node| {
            degrees(node, 5.0, "a number of degrees from 0 to 5")
        }) {
            extra_heat.rooms_by = by;
        }
        own.finish();
    }
    extra_heat
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::COPY_NAME;
    use crate::configuration::testing::{home_of, home_with, told};

    type TestResult = Result<(), Box<dyn std::error::Error>>;

    const FINE: &str = "client_id: an-id, data_goes_to_the_maker: true";

    fn read(section: &str) -> std::io::Result<(Option<Settings>, Vec<String>)> {
        let mut reading = home_with(&format!("vicare: {section}\n"))?;
        let settings = HeatPump::read(&mut reading, &HomeSettings::default());
        Ok((settings, told(reading)))
    }

    #[test]
    fn a_heat_pump_is_a_client_and_that_somebody_agrees() -> TestResult {
        let (settings, told) = read(&format!("{{{FINE}}}"))?;
        assert_eq!(told, [""; 0]);
        let mut maker = MakerSettings::new("an-id");
        maker.data_goes_to_the_maker = true;
        let mut expected = Settings {
            maker,
            extra_heat: ExtraHeat::default(),
            language: Lang::En,
        };
        assert_eq!(settings.as_ref(), Some(&expected));
        let more = "scan_interval: 120, redirect_uri: \"http://192.0.2.2:4200/\", token_file: \
                    maker.json, extra_heat: {minutes: 60, hot_water_by: 7.5, rooms_by: 1}, \
                    servers: {api: \"https://api.example.com/v3\"}";
        let (settings, told) = read(&format!("{{{FINE}, {more}}}"))?;
        assert_eq!(told, [""; 0]);
        expected.maker.every_seconds = 120;
        "http://192.0.2.2:4200/".clone_into(&mut expected.maker.redirect);
        expected.maker.token_file = Some("maker.json".into());
        "https://api.example.com/v3".clone_into(&mut expected.maker.servers.api);
        expected.extra_heat = ExtraHeat {
            minutes: 60,
            hot_water_by: 7.5,
            rooms_by: 1.0,
        };
        assert_eq!(settings, Some(expected));
        Ok(())
    }

    const NOBODY: &str = "line 1: nobody has agreed yet that data of your heat pump goes to its \
                          maker — set `data_goes_to_the_maker` if that is all right";

    /// What the file says now counts, and not what somebody has agreed to before.
    #[test]
    fn a_no_counts_at_the_next_start() -> TestResult {
        let before = format!("vicare: {{{FINE}}}\n");
        let read = |now: &str| -> std::io::Result<_> {
            let now = format!("vicare: {now}\n");
            let files = [("configuration.yaml", &*now), (COPY_NAME, &*before)];
            let mut reading = home_of(&files)?;
            let settings = HeatPump::read(&mut reading, &HomeSettings::default());
            Ok((settings, told(reading)))
        };
        for now in [
            "{client_id: an-id, data_goes_to_the_maker: false}",
            "{client_id: an-id}",
            "{client_id: an-id, data_goes_to_the_maker: false, scan_interval: 5}",
            "{client_id: an-id, data_goes_to_the_maker: perhaps}",
            "{client_id: !secret not-there, data_goes_to_the_maker: false}",
            // In two sections: one no is enough, wherever it stands.
            &format!("{{data_goes_to_the_maker: false}}\nvicare second: {{{FINE}}}"),
            &format!("{{{FINE}}}\nvicare second: {{data_goes_to_the_maker: false}}"),
        ] {
            let (settings, told) = read(now)?;
            assert_eq!(settings, None, "{now}");
            assert!(!told.is_empty(), "{now}");
        }
        // Any other mistake is as everywhere else.
        let (settings, told) = read(&format!("{{{FINE}, scan_interval: 5}}"))?;
        assert!(settings.is_some());
        assert_eq!(told.len(), 1, "{told:?}");
        // If nobody can read the file at all, what was before counts.
        let (settings, _) = read("{client_id: [")?;
        assert!(settings.is_some());
        Ok(())
    }

    #[test]
    fn a_mistake_is_said_in_its_line() -> TestResult {
        for (section, expected) in [
            ("", &[NOBODY][..]),
            ("{client_id: an-id}", &[NOBODY]),
            (
                "{data_goes_to_the_maker: true}",
                &["line 1: your heat pump needs `client_id`"],
            ),
            (
                &*format!("{{{FINE}, scan_interval: 5}}"),
                &["line 1: `scan_interval` needs a whole number from 60 to 3600, not `5`"],
            ),
            (
                &*format!("{{{FINE}, extra_heat: {{minutes: 2000, hot_water_by: -1}}}}"),
                &[
                    "line 1: `minutes` needs a whole number from 1 to 1440, not `2000`",
                    "line 1: `hot_water_by` needs a number of degrees from 0 to 50, not `-1`",
                ],
            ),
            (
                &*format!("{{{FINE}, servers: {{api: \"http://api.example.com\"}}}}"),
                &["line 1: `http://api.example.com` is no safe address"],
            ),
            (
                &*format!("{{{FINE}, extra_heat: {{rooms_by: 21}}}}"),
                &["line 1: `rooms_by` needs a number of degrees from 0 to 5, not `21`"],
            ),
            (
                &*format!("{{{FINE}, scan_intervall: 90}}"),
                &[
                    "line 1: `scan_intervall` is not a field of your heat pump; did you mean \
                     `scan_interval`?",
                ],
            ),
        ] {
            let (settings, told) = read(section)?;
            assert!(settings.is_none(), "{section}");
            assert_eq!(told, expected, "{section}");
        }
        Ok(())
    }

    /// Somebody who comes from an old file has a password there.
    #[test]
    fn what_home_assistant_had_there_is_not_repeated() -> TestResult {
        let (settings, told) = read(&format!("{{{FINE}, username: a-name, password: a-word}}"))?;
        assert!(settings.is_some());
        assert_eq!(
            told,
            [
                "line 1: `username` of your heat pump is not used yet",
                "line 1: `password` of your heat pump is not used yet"
            ]
        );
        Ok(())
    }
}
