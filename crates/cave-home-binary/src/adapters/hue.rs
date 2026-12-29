// SPDX-License-Identifier: Apache-2.0
//! What belongs to the Hue bridges. They need no section: `cave-home hue pair`
//! leaves a file about each bridge in the data folder, and the home looks for
//! them, also while it runs.

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading};
use crate::log::log_line;
use cave_home_finder::{Kind, Known};
use cave_home_hue::home::{
    BridgeState, HueConfig, HueDevices, HueStatus, Language, PairedBridge, StoredError, digits,
};
use std::collections::BTreeMap;
use std::future::{Future, ready};
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;
use tokio::task::JoinHandle;
use tokio::time::sleep;

pub struct Hue;

/// How often somebody looks how it is with the bridge.
const LOOK: Duration = Duration::from_secs(2);

pub struct Running {
    devices: Arc<HueDevices>,
    /// Tells of the bridge, and ends with it.
    watching: JoinHandle<()>,
}

impl Adapter for Hue {
    const NAME: &'static str = "your Hue bridge";
    /// The language of the names that sensors and buttons get.
    type Settings = Language;
    type Running = Running;

    fn read(_: &mut Reading, home: &HomeSettings) -> Option<Language> {
        Some(match word_of(home).as_str() {
            "de" => Language::German,
            "tr" => Language::Turkish,
            _ => Language::English,
        })
    }

    fn start(
        language: &Language,
        with: &With,
    ) -> impl Future<Output = Result<Running, NotNow>> + Send {
        ready(connect(*language, with))
    }

    /// The bridges that somebody has paired, also while the home runs. Each by its
    /// own id: a home can have several, so another one is new.
    fn known(_: &Language, folder: &Path) -> Vec<Known> {
        let paired = PairedBridge::all(folder).into_iter().flatten();
        let known = paired.map(|bridge| Known {
            kind: Some(Kind::HueBridge),
            id: Some(bridge.bridge_id().to_owned()),
            ..Known::default()
        });
        known.collect()
    }

    async fn stop(running: Running) {
        running.watching.abort();
        // It says that it was aborted, which is no news.
        let _ = running.watching.await;
        if let Some(devices) = Arc::into_inner(running.devices) {
            devices.stop().await;
        }
    }
}

/// The language of the home without its country, `de` for `de-AT`.
pub(super) fn word_of(home: &HomeSettings) -> String {
    let language = home.language.as_deref().unwrap_or_default();
    let language = language.split(['-', '_']).next().unwrap_or_default();
    language.to_ascii_lowercase()
}

fn connect(language: Language, with: &With) -> Result<Running, NotNow> {
    let config = HueConfig {
        data_dir: with.folder.clone(),
        language,
    };
    let paired = PairedBridge::all(&with.folder).into_iter().flatten();
    let paired: Vec<PairedBridge> = paired.collect();
    let count = paired.len();
    let mut told = Told::new();
    for bridge in paired {
        // The line comes first: what the bridge has to say follows it in the
        // log.
        let line = "your home connects to your Hue bridge".to_owned();
        log_line(&which(line, bridge.bridge_id(), count));
        told.insert(bridge.bridge_id().to_owned(), HueStatus::Connecting);
    }
    let devices = HueDevices::start(&config, &with.home);
    match devices {
        Ok(devices) => {
            let devices = Arc::new(devices);
            let watching = tokio::spawn(watch(devices.clone(), told));
            Ok(Running { devices, watching })
        }
        Err(StoredError::NotPaired) => Err(NotNow::Later(missing(&with.folder))),
        Err(error) => Err(NotNow::Later(Some(error.to_string()))),
    }
}

/// What is the matter if the home in `folder` has had bridges and the files of all
/// of them are missing.
fn missing(folder: &Path) -> Option<String> {
    let lost = PairedBridge::lost(folder);
    if lost.is_empty() {
        return None;
    }
    let digits = lost.iter().map(|id| digits(id));
    let commands = digits.map(|digits| format!("`cave-home hue forget {digits}`"));
    let commands: Vec<String> = commands.collect();
    let [them, files] = if lost.len() == 1 {
        ["it", "its file is"]
    } else {
        ["them", "their files are"]
    };
    Some(format!(
        "nobody can say how to reach {them} any more, because {files} missing. Pair {them} again \
         with `cave-home hue pair`, or have your home forget {them} with {}",
        commands.join(" and ")
    ))
}

/// How it was with each bridge when somebody was told last, by its id.
type Told = BTreeMap<String, HueStatus>;

/// Tells how it is with the bridges whenever that changes.
async fn watch(devices: Arc<HueDevices>, mut told: Told) {
    loop {
        for line in news(&devices.bridges(), &mut told) {
            log_line(&line);
        }
        sleep(LOOK).await;
    }
}

/// What is new about `bridges`, in the words for the person who can do something
/// about it.
fn news(bridges: &[BridgeState], told: &mut Told) -> Vec<String> {
    let mut news = Vec::new();
    told.retain(|id, _| {
        let is_there = bridges.iter().any(|bridge| bridge.bridge_id == *id);
        if !is_there {
            let digits = digits(id);
            news.push(format!(
                "your home has no connection to the Hue bridge {digits} any more"
            ));
        }
        is_there
    });
    for bridge in bridges {
        let id = &bridge.bridge_id;
        let before = told.insert(id.clone(), bridge.status).unwrap_or_else(|| {
            let line = "your home connects to your Hue bridge".to_owned();
            news.push(which(line, id, bridges.len()));
            HueStatus::Connecting
        });
        let now = bridge.status;
        if now == before {
            continue;
        }
        // The log is in one language.
        let line = match now.message(Language::English) {
            Some(message) => message,
            None if now == HueStatus::Connected && before != HueStatus::Connecting => {
                "your Hue bridge is there again"
            }
            None => continue,
        };
        news.push(which(line.to_owned(), id, bridges.len()));
    }
    news
}

/// `line` about the bridge with the id `bridge_id`, and which one that is if it
/// is one of several.
fn which(line: String, bridge_id: &str, count: usize) -> String {
    if count > 1 {
        format!("{line} (It is the one with {} on it.)", digits(bridge_id))
    } else {
        line
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::configuration::testing::home_with;

    fn bridge(id: &str, status: HueStatus) -> BridgeState {
        BridgeState {
            bridge_id: id.to_owned(),
            host: "192.0.2.21".to_owned(),
            status,
        }
    }

    #[test]
    fn each_bridge_is_told_when_something_changes_and_which_if_there_are_several() {
        use HueStatus::{Away, Connected, Connecting};
        const ONE: &str = "00005e005301";
        const OTHER: &str = "00005e005304";
        let mut told = Told::new();
        let mut hear = |bridges: &[BridgeState]| news(bridges, &mut told);
        let connects = "your home connects to your Hue bridge";
        assert_eq!(hear(&[bridge(ONE, Connecting)]), [connects]);
        assert_eq!(hear(&[bridge(ONE, Connected)]), [""; 0]);
        let away = Away.message(Language::English).unwrap_or_default();
        assert_eq!(hear(&[bridge(ONE, Away)]), [away]);
        assert_eq!(hear(&[bridge(ONE, Away)]), [""; 0]);
        assert_eq!(
            hear(&[bridge(ONE, Away), bridge(OTHER, Connecting)]),
            [format!("{connects} (It is the one with 005304 on it.)")]
        );
        let again = "your Hue bridge is there again (It is the one with 005301 on it.)";
        assert_eq!(
            hear(&[bridge(ONE, Connected), bridge(OTHER, Connected)]),
            [again]
        );
        let gone =
            |digits| format!("your home has no connection to the Hue bridge {digits} any more");
        assert_eq!(hear(&[bridge(OTHER, Connected)]), [gone("005301")]);
        assert_eq!(hear(&[]), [gone("005304")]);
    }

    /// The only bridge has lost its file: its lamps are away until somebody does
    /// something about it.
    #[test]
    fn a_bridge_without_its_file_is_told() -> Result<(), Box<dyn std::error::Error>> {
        let folder = std::env::temp_dir().join(format!("cave-home-lost-{}", std::process::id()));
        std::fs::create_dir_all(&folder)?;
        assert_eq!(missing(&folder), None);
        std::fs::write(folder.join("hue-bridge-02005eaa0001.known"), "")?;
        let one = missing(&folder).unwrap_or_default();
        std::fs::write(folder.join("hue-bridge-02005eaa0002.known"), "")?;
        let two = missing(&folder).unwrap_or_default();
        std::fs::remove_dir_all(&folder)?;
        assert!(one.contains("`cave-home hue pair`"), "{one}");
        assert!(one.contains("`cave-home hue forget aa0001`"), "{one}");
        assert!(two.contains("aa0001") && two.contains("aa0002"), "{two}");
        // One is "it", and two are "them".
        assert!(
            one.contains("its file is") && !one.contains("their"),
            "{one}"
        );
        assert!(
            two.contains("their files are") && !two.contains(" it "),
            "{two}"
        );
        Ok(())
    }

    #[test]
    fn the_names_are_in_the_language_of_the_home_if_the_bridge_has_it() -> std::io::Result<()> {
        for (language, expected) in [
            (None, Language::English),
            (Some("de"), Language::German),
            (Some("DE-at"), Language::German),
            (Some("tr_TR"), Language::Turkish),
            (Some("fr"), Language::English),
            (Some("den"), Language::English),
        ] {
            let home = HomeSettings {
                language: language.map(str::to_owned),
                ..HomeSettings::default()
            };
            let read = Hue::read(&mut home_with("")?, &home);
            assert_eq!(read, Some(expected), "{language:?}");
        }
        Ok(())
    }

    #[test]
    fn the_bridges_that_are_paired_are_nothing_new() -> Result<(), Box<dyn std::error::Error>> {
        let folder = std::env::temp_dir().join(format!("cave-home-paired-{}", std::process::id()));
        std::fs::create_dir_all(&folder)?;
        assert_eq!(Hue::known(&Language::English, &folder), []);
        let certificate = "ab".repeat(32);
        for (file, id) in [
            ("hue-bridge.json", "02005eaa0001"),
            ("hue-bridge-02005eaa0002.json", "02005eaa0002"),
        ] {
            let content = format!(
                r#"{{"version": 1, "host": "192.0.2.21", "bridge_id": "{id}",
                "application_key": "example", "certificate": "{certificate}"}}"#
            );
            std::fs::write(folder.join(file), content)?;
        }
        let known = Hue::known(&Language::English, &folder);
        std::fs::remove_dir_all(&folder)?;
        // Not the kind alone: a third one is still new.
        let expected = ["02005eaa0001", "02005eaa0002"].map(|id| Known {
            kind: Some(Kind::HueBridge),
            id: Some(id.to_owned()),
            ..Known::default()
        });
        assert_eq!(known, expected);
        Ok(())
    }
}
