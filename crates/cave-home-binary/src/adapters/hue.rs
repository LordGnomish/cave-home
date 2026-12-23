// SPDX-License-Identifier: Apache-2.0
//! What belongs to the Hue bridges. They need no section: `cave-home hue pair`
//! leaves a file about each bridge in the data folder, and the home looks for
//! them, also while it runs.

use super::{Adapter, NotNow, With};
use crate::configuration::{HomeSettings, Reading};
use crate::log::log_line;
use cave_home_hue::home::{
    BridgeState, HueConfig, HueDevices, HueStatus, Language, PairedBridge, StoredError,
};
use std::collections::BTreeMap;
use std::future::{Future, ready};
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
        let language = home.language.as_deref().unwrap_or_default();
        let language = language.split(['-', '_']).next().unwrap_or_default();
        Some(match language.to_ascii_lowercase().as_str() {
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

    async fn stop(running: Running) {
        running.watching.abort();
        // It says that it was aborted, which is no news.
        let _ = running.watching.await;
        if let Some(devices) = Arc::into_inner(running.devices) {
            devices.stop().await;
        }
    }
}

fn connect(language: Language, with: &With) -> Result<Running, NotNow> {
    let config = HueConfig {
        data_dir: with.folder.clone(),
        language,
    };
    let paired = PairedBridge::all(&with.folder).into_iter().flatten();
    let mut told = Told::new();
    for bridge in paired {
        // The line comes first: what the bridge has to say follows it in the
        // log.
        log_line("your home connects to your Hue bridge");
        told.insert(bridge.bridge_id().to_owned(), HueStatus::Connecting);
    }
    let devices = HueDevices::start(&config, &with.home);
    match devices {
        Ok(devices) => {
            let devices = Arc::new(devices);
            let watching = tokio::spawn(watch(devices.clone(), told));
            Ok(Running { devices, watching })
        }
        Err(StoredError::NotPaired) => Err(NotNow::Later(None)),
        Err(error) => Err(NotNow::Later(Some(error.to_string()))),
    }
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
            news.push("your home has forgotten a Hue bridge".to_owned());
        }
        is_there
    });
    for bridge in bridges {
        let id = &bridge.bridge_id;
        let before = told.insert(id.clone(), bridge.status).unwrap_or_else(|| {
            news.push("your home connects to your Hue bridge".to_owned());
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
        // Which one it is counts only if there are several.
        let digits = id.get(id.len().saturating_sub(6)..).unwrap_or(id);
        news.push(if bridges.len() > 1 {
            format!("{line} (It is the one with {digits} on it.)")
        } else {
            line.to_owned()
        });
    }
    news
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
            [connects]
        );
        let again = "your Hue bridge is there again (It is the one with 005301 on it.)";
        assert_eq!(
            hear(&[bridge(ONE, Connected), bridge(OTHER, Connected)]),
            [again]
        );
        let gone = "your home has forgotten a Hue bridge";
        assert_eq!(hear(&[bridge(OTHER, Connected)]), [gone]);
        assert_eq!(hear(&[]), [gone]);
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
}
